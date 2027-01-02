use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

#[path = "support/compact_temp.rs"]
mod compact_temp;

const BIN: &str = env!("CARGO_BIN_EXE_keel");

fn isolated(mut cmd: Command, dir: &Path) -> Command {
    let home = dir.parent().unwrap().join("home");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(dir.join(".git")).unwrap();
    cmd.current_dir(dir)
        .env("KEEL_CEILING_DIRS", dir.parent().unwrap())
        .env("KEEL_COMPACT_AUTO_SYNC", "off")
        .envs(
            [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "XDG_STATE_HOME",
                "XDG_CACHE_HOME",
                "XDG_CONFIG_HOME",
                "TEMP",
                "TMP",
                "TMPDIR",
            ]
            .map(|k| (k, &home)),
        );
    for key in [
        "KEEL_CONTEXT_URL",
        "KEEL_CONTEXT_KEY",
        "KEEL_CONTEXT_CONFIG",
        "KEEL_COMPACT_STORAGE",
        "KEEL_COMPACT_CONFIG",
        "KEEL_COMPACT_MAX_CACHE_MB",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn keel(dir: &Path) -> Command {
    isolated(Command::new(BIN), dir)
}

fn metadata(dir: &Path, args: &[&str]) -> Value {
    let out = keel(dir).arg("--json").args(args).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn filter(dir: &Path, format: &str, raw: &[u8]) -> Output {
    let mut child = keel(dir)
        .args(["compact", "--format", format])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(raw).unwrap());
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{result:?}");
        result
    })
}

fn source() -> String {
    (0..160)
        .map(|i| format!("pub fn record_{i}() -> u32 {{ {i} }}\n"))
        .collect::<String>()
        + "// tail: keep this diagnostic\n"
}

fn fmt_changes() -> String {
    let context = "     let original_value = read_from_fixture();\n".repeat(3);
    format!(
        "Diff in C:\\src dir\\lib.rs:42:\n{context}-    let a=1;\n+    let a = 1;\n{context}Diff in src/main.rs:83:\n{context}-fn main(){{}}\n+fn main() {{}}\n{context}error[E9000]: stopped\n --> src/main.rs:85:1\n"
    )
}

#[test]
fn github_stdin_preserves_evidence_and_records_counts_only() {
    let temp = compact_temp::tempdir();
    let repo = temp.path().join("repo");
    let mut cases = vec![
        (
            "gh-source",
            source(),
            vec!["pub fn record_0", "pub fn record_159", "tail: keep"],
        ),
        (
            "gh-view",
            "ci\tBuild\t2027-01-01T01:02:03Z ordinary progress\n".repeat(90)
                + "ci\tBuild\t2027-01-01T01:02:04Z ##[error]bad value\n- expected\n+ actual\n##[error]Process completed with exit code 37.\n",
            vec!["##[error]bad value", "- expected\n+ actual", "exit code 37"],
        ),
        (
            "gh-view",
            "completed\tsuccess\tlint\tmain\tpush\t101\n".repeat(90)
                + "completed\ttimed_out\timportant run\t102\ncompleted\tfailure\tcompile\t103\n",
            vec!["timed_out\timportant run", "failure\tcompile"],
        ),
        (
            "gh-view",
            format!(
                "title:\tFixture\n## Report\n{}| API | FAILED | src/a.ts:12 |\n##[error]exit code 38\n",
                "| check | unchanged |\n".repeat(90)
            ),
            vec!["title:\tFixture", "FAILED | src/a.ts:12", "exit code 38"],
        ),
    ];
    let diff = format!(
        "diff --git a/src/lib.rs b/src/lib.rs\nindex 1234..5678 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,101 +1,101 @@\n{}-original\n+replacement\n{}",
        " unchanged context\n".repeat(50),
        " unchanged context\n".repeat(50)
    );
    cases.push((
        "gh-view",
        diff,
        vec!["src/lib.rs", "@@ -1,101", "-original", "+replacement"],
    ));
    let runs = cases.len();
    for (kind, input, keep) in cases {
        let result = filter(&repo, kind, input.as_bytes());
        let display = String::from_utf8(result.stdout).unwrap();
        assert!(display.len() < input.len(), "{kind}: {display}");
        assert!(result.stderr.is_empty());
        for text in keep {
            assert!(display.contains(text), "{text}: {display}");
        }
    }
    assert_eq!(
        metadata(&repo, &["gain", "--project"])["totals"]["runs"],
        runs
    );
    assert_eq!(metadata(&repo, &["output", "list"]), json!([]));
}

#[test]
fn build_stdin_keeps_failures_without_assuming_success_or_losing_the_last_diagnostic() {
    let temp = compact_temp::tempdir();
    let repo = temp.path().join("repo");
    let tail = format!(
        "FAIL src/client.ts\n- expected\n+ actual: {}END\n    at helper (node_modules/runner.js:1:2)\nSKIP service\nEXECUTED fixture\nTests: 1 failed\nnpm verbose exit 37\nnpm verbose code 37\n",
        "x".repeat(250)
    );
    for (kind, progress) in [
        ("developer", " ✓ src/client.test.ts (7 tests) 12ms\n"),
        ("node-test", "ok 3 - request\n"),
        ("cargo-test", "test smoke ... ok\n"),
        ("cargo-build", "    Checking fixture v0.1.0\n"),
        ("pytest", "tests/test_client.py::test_smoke PASSED\n"),
    ] {
        let input = progress.repeat(140) + &tail;
        let result = filter(&repo, kind, input.as_bytes());
        assert_eq!(result.stdout, tail.as_bytes(), "{kind}");
        assert!(result.stdout.len() + result.stderr.len() < input.len());
    }
    for kind in [
        "gh-source",
        "gh-view",
        "developer",
        "cargo-test",
        "node-test",
    ] {
        for raw in [
            b"{\"status\":\"ok\"}\r\n".as_slice(),
            b"a\0b\n",
            b"\xff\xfe\x00",
        ] {
            let out = filter(&repo, kind, raw);
            assert_eq!(out.stdout, raw);
            assert!(out.stderr.is_empty());
        }
    }
}

#[test]
fn native_gh_and_cargo_fmt_run_once_keep_status_and_separate_transcript_policies() {
    let temp = compact_temp::tempdir();
    let dir = temp.path();
    let repo = dir.join("repo");
    let gh = dir.join(format!("gh{}", std::env::consts::EXE_SUFFIX));
    let cargo = dir.join(format!("cargo{}", std::env::consts::EXE_SUFFIX));
    fs::write(dir.join("mock.rs"), r#"
        use std::{env, fs, io::{self, Write}};
        fn main() {
            fs::OpenOptions::new().append(true).create(true).open("calls").unwrap().write_all(b"x").unwrap();
            assert_eq!(env::args().skip(1).collect::<Vec<_>>().join("\n"), fs::read_to_string("args").unwrap());
            io::stdout().write_all(&fs::read("fixture").unwrap()).unwrap();
            std::process::exit(37);
        }
    "#).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir)
            .args(["mock.rs", "-o"])
            .arg(&gh)
            .status()
            .unwrap()
            .success()
    );
    fs::copy(&gh, &cargo).unwrap();
    let run = |tool: &Path, args: &[&str], input: &str| {
        let mut cmd = keel(&repo);
        fs::write(repo.join("args"), args.join("\n")).unwrap();
        fs::write(repo.join("fixture"), input).unwrap();
        let before = fs::read(repo.join("calls")).unwrap_or_default().len();
        let result = cmd
            .args(["run", "--compact", "--"])
            .arg(tool)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(37), "{result:?}");
        assert_eq!(fs::read(repo.join("calls")).unwrap().len(), before + 1);
        result
    };
    let raw = source();
    let result = run(
        &gh,
        &[
            "api",
            "repos/org/repo/contents/lib.rs?ref=release/v1.3.2",
            "-H",
            "Accept: application/vnd.github.raw+json",
        ],
        &raw,
    );
    assert!(result.stderr.is_empty());
    assert!(result.stdout.len() < raw.len());
    assert!(result.stdout.ends_with(b"// tail: keep this diagnostic\n"));
    #[cfg(windows)]
    {
        let script = "gh api 'repos/org/repo/contents/lib.rs?ref=release/v1.3.2' -H 'Accept: application/vnd.github.raw+json' | Select-Object -First 200";
        let rewrite = metadata(&repo, &["rewrite", script]);
        let proposal = rewrite["command"].as_str().unwrap();
        assert!(
            proposal.starts_with(script) && proposal.contains("keel compact --format gh-source")
        );
        let shell = Path::new(&std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let piped = isolated(Command::new(shell), &repo)
            .env(
                "PATH",
                std::env::join_paths([dir, Path::new(BIN).parent().unwrap()]).unwrap(),
            )
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("{proposal}; exit $LASTEXITCODE"))
            .output()
            .unwrap();
        assert_eq!(piped.status.code(), Some(37), "{piped:?}");
        assert_eq!(fs::read(repo.join("calls")).unwrap(), b"xx");
        assert!(piped.stderr.is_empty() && piped.stdout.len() < raw.len());
        assert!(
            String::from_utf8(piped.stdout)
                .unwrap()
                .contains("pub fn record_159")
        );
    }
    let log = "ci\tBuild\t2027-01-01T01:02:03Z building test case\n".repeat(60)
        + "ci\tBuild\t2027-01-01T01:02:04Z ##[error]Process completed with exit code 37.\n";
    let failed = run(&gh, &["run", "view", "101", "--log-failed"], &log);
    assert!(failed.stdout.len() < log.len() && failed.stderr.is_empty());
    assert!(
        failed
            .stdout
            .ends_with(b"##[error]Process completed with exit code 37.\n")
    );
    let runs = || metadata(&repo, &["gain", "--project"])["totals"]["runs"].clone();
    let before = runs();
    for (command, args) in [
        (
            "gh pr view 7 --jq .",
            ["pr", "view", "7", "--jq", "."].as_slice(),
        ),
        (
            "gh api repos/org/repo/contents/lib.rs -H 'Authorization: fixture'",
            &[
                "api",
                "repos/org/repo/contents/lib.rs",
                "-H",
                "Authorization: fixture",
            ],
        ),
    ] {
        assert_eq!(
            metadata(&repo, &["rewrite", command])["outcome"],
            "passthrough"
        );
        let bypassed = run(&gh, args, &raw);
        assert_eq!(bypassed.stdout, raw.as_bytes());
        assert!(bypassed.stderr.is_empty());
        assert_eq!(runs(), before);
    }
    assert_eq!(metadata(&repo, &["output", "list"]), json!([]));
    let diff = fmt_changes();
    let result = run(&cargo, &["fmt", "--check"], &diff);
    assert!(result.stdout.len() + result.stderr.len() < diff.len());
    let summary = String::from_utf8(result.stdout).unwrap();
    for text in [
        "C:\\src dir\\lib.rs:42:",
        "src/main.rs:83:",
        "-    let a=1;",
        "+    let a = 1;",
        "-fn main(){}",
        "+fn main() {}",
        "error[E9000]: stopped",
        "--> src/main.rs:85:1",
    ] {
        assert!(summary.contains(text), "{text}: {summary}");
    }
    let stderr = String::from_utf8(result.stderr).unwrap();
    let id = stderr
        .split_once("keel output show ")
        .unwrap()
        .1
        .trim_end()
        .trim_end_matches(']');
    let recovered = keel(&repo)
        .args(["output", "show", id, "--full"])
        .output()
        .unwrap();
    assert!(recovered.status.success());
    assert_eq!(recovered.stdout, diff.as_bytes());
}

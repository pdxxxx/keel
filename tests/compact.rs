use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

const BIN: &str = env!("CARGO_BIN_EXE_keel");

fn keel(dir: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .current_dir(dir)
        .envs(
            [
                "HOME",
                "USERPROFILE",
                "LOCALAPPDATA",
                "APPDATA",
                "XDG_CACHE_HOME",
            ]
            .map(|name| (name, dir)),
        )
        .env("KEEL_CEILING_DIRS", dir)
        .env_remove("KEEL_CONTEXT_URL")
        .env_remove("KEEL_CONTEXT_KEY")
        .env_remove("KEEL_CONTEXT_CONFIG");
    command
}

fn feed(command: &mut Command, bytes: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(bytes).unwrap());
        child.wait_with_output().unwrap()
    })
}

fn filter(format: &str, bytes: &[u8]) -> Vec<u8> {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join(".keel")).unwrap();
    let result = feed(
        // These fixtures verify the reversible formatter's legends and sampling.
        keel(home.path())
            .env("KEEL_COMPACT_PROFILE", "balanced")
            .args(["compact", "--format", format]),
        bytes,
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stderr.is_empty());
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    assert_eq!(fs::read_dir(home.path().join(".keel")).unwrap().count(), 0);
    result.stdout
}

fn reduced(format: &str, input: &str, preserved: &[&str]) -> String {
    let result = String::from_utf8(filter(format, input.as_bytes())).unwrap();
    let before = input.chars().count();
    let after = result.chars().count();
    println!("{format}: {before} -> {after} characters");
    assert!(after < before, "{format}: {result}");
    for detail in preserved {
        assert!(
            result.contains(detail),
            "{format} missing {detail}: {result}"
        );
    }
    result
}

#[test]
fn cargo_keeps_actual_failures_counts_and_execution_evidence() {
    let failures = concat!(
        "test engine::red ... FAILED\r\n",
        "test engine::blue ... FAILED\r\n",
        "thread 'engine::red' panicked at src/红.rs:17:8:\r\n",
        "assertion failed: one != two\r\n",
        "thread 'engine::blue' panicked at src/blue.rs:18:9:\r\n",
        "left: 1, right: 9\r\n",
        "failures:\r\n    engine::red\r\n    engine::blue\r\n",
        "test result: FAILED. 497 passed; 2 failed; 1 ignored; 0 filtered out\r\n",
    );
    let noise = "\x1b[32mtest engine::skips_failure ... ok\x1b[0m\r\n".repeat(497);
    let run = |marker: &str| {
        let input = format!("[truncated: omitted 903 chars]\r\n{marker}\r\n{noise}{failures}");
        let result = reduced(
            "cargo-test",
            &input,
            &[
                marker,
                "[truncated: omitted 903 chars]",
                "src/红.rs:17:8",
                "src/blue.rs:18:9",
                "assertion failed: one != two",
                "left: 1, right: 9",
                "497 passed; 2 failed; 1 ignored",
            ],
        );
        assert_eq!(result.matches("2 failed").count(), 1);
        result
    };
    assert_ne!(
        run("SKIP PostgreSQL: fixture not set"),
        run("EXECUTED PostgreSQL: body ran")
    );
}

#[test]
fn no_success_inferred_from_compiler_failure() {
    let progress = "    Checking library v1.2.3\n   Compiling helper v4.5.6\n".repeat(100);
    let detail = "error[E0432]: unresolved import\n  --> src/bad.rs:9:2\n   |\n9  | use missing::Thing;\nhelp: add the module\nerror: could not compile `sample`";
    for family in ["cargo-build", "cargo-test", "cargo-clippy", "cargo-check"] {
        let result = reduced(family, &format!("{progress}{detail}"), &[detail]);
        assert!(!result.contains("passed") && !result.contains("test result:"));
    }
}

#[test]
fn preserves_pytest_and_node_failure_context() {
    let pytest = format!(
        "{}{}\n{}",
        "tests/package/test_demo.py::test_timeout PASSED     [ 50%]\n".repeat(100),
        "tests/package/test_demo.py::test_missing FAILED",
        "tests/package/test_demo.py:19: AssertionError\nE   assert left == right\nSKIPPED [1] missing fixture\n==== 1 failed, 100 passed, 1 skipped in 1.5s ====\n"
    );
    reduced(
        "pytest",
        &pytest,
        &[
            "test_missing FAILED",
            "test_demo.py:19",
            "E   assert left == right",
            "SKIPPED [1]",
            "1 failed, 100 passed, 1 skipped",
        ],
    );
    let node = format!(
        "TAP version 13\n{}{}",
        (1..=100)
            .map(|number| format!("# Subtest: works {number}\nok {number} - works {number}\n"))
            .collect::<String>(),
        "not ok 101 - rejects path\n  error: wrong value\n  at test.js:31:12\nok 102 - db # SKIP\n# tests 102\n# pass 100\n# fail 1\n# skipped 1\n"
    );
    reduced(
        "node-test",
        &node,
        &[
            "not ok 101",
            "wrong value",
            "test.js:31:12",
            "# SKIP",
            "# fail 1",
            "# skipped 1",
        ],
    );
}

#[test]
fn keeps_git_changes_and_search_locations() {
    let status = format!(
        "On branch main\nChanges not staged for commit:\n{}\nUntracked files:\n\tnew.txt\n",
        (0..30)
            .map(|number| format!("\tmodified:   src/模块 {number}.rs\n"))
            .collect::<String>()
    );
    reduced(
        "git-status",
        &status,
        &[
            "On branch main",
            "Changes not staged",
            "src/模块 0.rs",
            "src/模块 29.rs",
            "new.txt",
        ],
    );
    let diff = format!(
        "diff --git a/foo b/foo\n--- a/foo\n+++ b/foo\n@@ -1,41 +1,41 @@ fn example()\n{}-old value\n+new value\n",
        " unchanged context\n".repeat(40)
    );
    reduced(
        "git-diff",
        &diff,
        &[
            "not a patch",
            "+++ b/foo",
            "@@ -1,41 +1,41",
            "-old value",
            "+new value",
        ],
    );
    let log = (0..25).map(|number| format!("commit {number:040x}\nAuthor: Mock Person <user@example.invalid>\nDate:   Thursday\n\n    revision {number}\n\n")).collect::<String>();
    reduced(
        "git-log",
        &log,
        &[
            "Author: Mock",
            "revision 0",
            "revision 24",
            "0000000000000000000000000000000000000018",
        ],
    );
    let matches = (1..=99)
        .map(|number| format!("C:\\long path\\src\\文件.rs:{number}:8:instance {number}\n"))
        .collect::<String>();
    reduced(
        "rg",
        &matches,
        &[
            "C:\\long path\\src\\文件.rs:1:8:",
            ":53:8:instance 53",
            ":99:8:instance 99",
        ],
    );
}

#[test]
fn only_explicit_json_and_repeated_log_formats_reduce_their_payloads() {
    let mut rows = vec![json!({"ok":true,"duration":12}); 97];
    rows[41] = json!({"error": "disk full", "file": "src/file.rs:19"});
    rows[58] = json!({"status": "EXECUTED PostgreSQL"});
    let raw = serde_json::to_string_pretty(&json!({
        "items":rows, "failures":["one","two","keep this third detail","four"]
    }))
    .unwrap();
    reduced(
        "json",
        &raw,
        &[
            "object, 2 keys",
            "keep this third detail",
            "array entries omitted",
            "disk full",
            "src/file.rs:19",
            "EXECUTED PostgreSQL",
        ],
    );
    for family in ["log", "cargo-test", "unknown"] {
        assert_eq!(filter(family, raw.as_bytes()), raw.as_bytes());
    }
    let log = format!(
        "{}\nerror: distinct failure\n  at main.rs:42\n",
        "waiting for a response\n".repeat(200)
    );
    reduced(
        "log",
        &log,
        &["199 repeated", "distinct failure", "main.rs:42"],
    );
}

#[test]
fn json_sampling_uses_decoded_lines_and_refuses_ambiguous_objects() {
    for separator in [" ", "\n", "\r\n", "\t"] {
        let mut outputs = Vec::new();
        for marker in ["SKIP", "EXECUTED"] {
            let mut rows = vec![json!({"result":"ordinary item"}); 16];
            rows[8] = json!({"logs":[{"output":format!("start{separator}{marker} PostgreSQL integration")}]});
            rows[9] = json!({"output":"start\n--> src/fixture.rs:32:1"});
            rows[10] = json!({"output":"start\ntest result: ok. 77 passed"});
            let raw = json!({"rows":rows}).to_string();
            let rendered = reduced(
                "json",
                &raw,
                &[
                    marker,
                    "--> src/fixture.rs:32:1",
                    "test result: ok. 77 passed",
                ],
            );
            outputs.push(rendered);
        }
        assert_ne!(outputs[0], outputs[1]);
    }
    for key in ["status", r"stat\u0075s"] {
        let object = format!(
            r#"{{"status":"EXECUTED PostgreSQL integration with diagnostics at src/fixture.rs:32:1","{key}":"ok"}}"#
        );
        for raw in [object.clone(), format!("  {{\"items\":[{object}]}}\r\n")] {
            assert_eq!(filter("json", raw.as_bytes()), raw.as_bytes());
        }
    }
    let ordinary = json!(vec![json!({"value":"ordinary item"}); 16]).to_string();
    reduced("json", &ordinary, &["13 array entries omitted"]);
    let oversized = json!({"field":"x".repeat(280_000)}).to_string();
    assert_eq!(filter("json", oversized.as_bytes()), oversized.as_bytes());
}

#[test]
fn decoded_json_preserves_nested_locations_and_protected_keys() {
    for (line, column) in [(91, 4), (53, 8)] {
        let position = format!("{line}:{column}");
        let span = format!("src/诊断.rs:{position}");
        let mut rows = vec![json!({"output":"ordinary item"}); 31];
        for nested in [
            json!({"output":format!("before\n-->\t{span}")}),
            json!({"output":format!("before\r\n{span}")}),
            json!({"output":format!("before\tD:\\work\\模块\\file.rs:{position}")}),
        ] {
            rows[15] = json!({"task":[nested]});
            let raw = serde_json::to_string(&rows).unwrap();
            reduced("json", &raw, &[&position, "27 array entries omitted"]);
        }
        for key in ["locations", "stack", "context", "diagnostics"] {
            rows[15] =
                json!({"task":[{(key):[{"file":"src/诊断.rs","line":line,"column":column}]}]});
            let raw = serde_json::to_string(&rows).unwrap();
            reduced(
                "json",
                &raw,
                &[
                    "src/诊断.rs",
                    &format!("\"line\":{line}"),
                    &format!("\"column\":{column}"),
                    "27 array entries omitted",
                ],
            );
        }
    }
}

#[test]
fn decoded_coordinate_objects_survive_sampling_under_arbitrary_parents() {
    let mut rows = vec![json!({"output":"ordinary item"}); 31];
    for (line, column) in [(91, 4), (53, 8), (0, 0)] {
        let position = json!({"column":column, "file":"src/诊断.rs", "line":line, "note":"site"});
        for item in [
            position.clone(),
            json!({"source":position}),
            json!({"task":[{"other":[[position]]}]}),
        ] {
            rows[15] = item;
            let raw = serde_json::to_string(&rows)
                .unwrap()
                .replace("\"line\":", r#""l\u0069ne":"#);
            let result = reduced("json", &raw, &["27 array entries omitted"]);
            let (_, body) = result.split_once('\n').unwrap();
            let kept: Vec<Value> = serde_json::from_str(body).unwrap();
            assert_eq!(kept[2], rows[15]);
        }
    }
    for item in [
        json!({"file":"src/诊断.rs", "line":91}),
        json!({"line":1, "column":0}),
        json!({"file":null, "line":1, "column":0}),
        json!({"file":"ordinary", "line":"routine", "column":0}),
    ] {
        rows[15] = item;
        let raw = serde_json::to_string(&rows).unwrap();
        reduced("json", &raw, &["28 array entries omitted"]);
    }
    let raw = r#"  [{"file":"src/a.rs","line":91,"l\u0069ne":53,"column":4},0,0,0,0,0,0,0,0,0]"#;
    assert_eq!(filter("json", raw.as_bytes()), raw.as_bytes());
}

#[test]
fn invalid_unknown_short_and_machine_inputs_round_trip_without_execution() {
    let bytes = [b"test a ... ok\n".repeat(40), b"\xff\xfe\x00\x80".to_vec()].concat();
    for (format, input) in [
        ("cargo-test", bytes.as_slice()),
        ("cargo-test", b"not UTF-8 \xf0\x90"),
        ("cargo-test", b"test short ... ok\r\n"),
        ("cargo-test", b"one\r\ntwo\r\nthree"),
        ("log", b"prompt\x1b[2J\nprompt\x1b[2J\n"),
        ("json", b"{\"oops\":invalid}"),
        ("json", b"{\"a\":1}"),
        ("unknown", b"echo do-not-run > executed\n"),
        ("unknown", b"\xff\x00\r\n"),
        ("log", b""),
    ] {
        assert_eq!(filter(format, input), input);
    }
}

#[test]
fn only_explicit_json_summarizes_and_records_machine_stdin() {
    let home = compact_temp::tempdir();
    let dir = home.path();
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let command = || {
        let mut command = keel(dir);
        command
            .current_dir(&repo)
            .env("XDG_STATE_HOME", dir)
            .env_remove("KEEL_COMPACT_STORAGE");
        command
    };
    let metadata = |args: &[&str]| {
        let result = command().args(args).arg("--json").output().unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let items = "{\"event\":\"task\"},\r\n".repeat(18_000) + "{\"event\":\"last\"}]\r\n";
    let large = format!("[ {items}");
    let blank = " \r\n".repeat(92_000);
    let samples = [
        large.clone(),
        format!(" [{items}"),
        format!("{blank}{{\"event\":\"🐳\"}}\r\n"),
        format!(
            "{}\t[ true, {}null]\n",
            " ".repeat(278_528),
            "1,".repeat(150_000)
        ),
    ];
    for family in ["log", "cargo-test"] {
        for input in &samples {
            let output = feed(
                command().args(["compact", "--format", family]),
                input.as_bytes(),
            );
            assert!(output.status.success() && output.stderr.is_empty());
            assert!(output.stdout == input.as_bytes());
        }
    }
    assert_eq!(metadata(&["gain", "--project"])["totals"]["runs"], 0);
    assert_eq!(metadata(&["output", "list"]), json!([]));
    let small = format!("[\t{}0]\n", "{\"event\":\"task\"}, ".repeat(40));
    for (input, reduced) in [(&small, false), (&large, true)] {
        let output = feed(
            command().args(["compact", "--format", "json"]),
            input.as_bytes(),
        );
        assert!(output.status.success());
        if reduced {
            assert!(output.stderr.starts_with(b"[keel: "));
            assert!(output.stdout.len() < input.len());
        } else {
            assert!(output.stderr.is_empty());
            assert!(output.stdout == input.as_bytes());
        }
        let entries = metadata(&["output", "list"]);
        let id = entries[0]["outputId"].as_str().unwrap();
        let full = metadata(&["output", "show", id, "--full"]);
        assert!(full["text"] == *input && full["partial"] == false);
    }
    let gain = metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 2);
    assert_eq!(gain["totals"]["recoveredRuns"], 2);
}

#[test]
fn large_filter_is_bounded_without_losing_first_and_last_errors() {
    let input = format!(
        "error: first\n  --> src/open.rs:1:1\n{}error: last\n  --> src/close.rs:2:3\n",
        "test suits::timeout_and_failure ... ok\n".repeat(160_000)
    );
    let result = reduced(
        "cargo-test",
        &input,
        &["src/open.rs:1:1", "src/close.rs:2:3"],
    );
    assert!(result.len() < 4096);
    let raw = "🌏".repeat(90_000);
    assert_eq!(filter("log", raw.as_bytes()), raw.as_bytes());
}

#[test]
fn literal_argv_nested_cwd_environment_stdin_and_status_are_preserved_once() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("repo/work space/深");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir(temp.path().join("repo/.git")).unwrap();
    let script = r#"const fs = require("node:fs");
fs.appendFileSync("runs","x");
process.stdout.write(JSON.stringify([process.argv.slice(1), process.cwd(), process.env.SYNTHETIC, fs.readFileSync(0,"utf8")]));
process.stderr.write("stderr-only");
process.exitCode = Number(process.env.CHILD_EXIT);"#;
    let args = [
        "",
        "two words",
        "a't\"b",
        "trailing\\",
        "&&",
        "$()",
        "a|b",
        "%PATH%",
        "🐱",
        "--json",
        "-C",
        "--full",
        "--",
        "--help",
    ];
    for code in [0, 1, 7, 101] {
        let mut command = keel(&dir);
        command
            .env("HOME", temp.path())
            .env("USERPROFILE", temp.path())
            .env("KEEL_CEILING_DIRS", temp.path())
            .env("SYNTHETIC", "原始值")
            .env("CHILD_EXIT", code.to_string())
            .args(["run", "--compact", "--", "node", "-e", script, "--"])
            .args(args);
        let result = feed(&mut command, b"input\n");
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        assert_eq!(result.stderr, b"stderr-only");
        let values: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(values[0], json!(args));
        assert_eq!(
            fs::canonicalize(values[1].as_str().unwrap()).unwrap(),
            fs::canonicalize(&dir).unwrap()
        );
        assert_eq!(values[2], "原始值");
        assert_eq!(values[3], "input\n");
    }
    assert_eq!(fs::read(dir.join("runs")).unwrap(), b"xxxx");
    assert!(!temp.path().join("repo/.keel").exists());
    for args in [
        &["run", "node"][..],
        &["run", "--"],
        &["run", "--full", "--compact", "--", "node"],
    ] {
        assert!(!keel(&dir).args(args).output().unwrap().status.success());
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_argv_and_child_signal_survive_inheritance() {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::process::ExitStatusExt;
    let temp = tempfile::tempdir().unwrap();
    let bytes = vec![0xff, 0x80, b'x'];
    let printed = keel(temp.path())
        .args(["run", "--", "printf", "%s"])
        .arg(std::ffi::OsString::from_vec(bytes.clone()))
        .output()
        .unwrap();
    assert_eq!(printed.stdout, bytes);
    let signalled = keel(temp.path())
        .args([
            "run",
            "--",
            "node",
            "-e",
            "process.kill(process.pid,'SIGTERM')",
        ])
        .output()
        .unwrap();
    assert_eq!(signalled.status.signal(), Some(15));
}

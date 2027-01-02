use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "support/compact_temp.rs"]
mod compact_temp;
#[path = "support/wait.rs"]
mod wait;

const BIN: &str = env!("CARGO_BIN_EXE_keel");
const CASE: &str = "KEEL_SYNTHETIC_COMPACT_CHILD";

fn emit(mode: &str) -> ! {
    fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open("calls")
        .unwrap()
        .write_all(b"x")
        .unwrap();
    if mode == "wait" {
        let mut lock = fs::OpenOptions::new();
        lock.create_new(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            lock.share_mode(0);
        }
        let guard = lock.open("held").unwrap();
        guard.lock().unwrap();
        fs::write("ready", b"ok").unwrap();
        std::thread::sleep(Duration::from_secs(60));
        std::process::exit(5);
    }
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    if mode == "interior" {
        stdout
            .write_all(&fs::read("interior.log").unwrap())
            .unwrap();
        stderr.write_all("stderr 尾部 🦀\n".as_bytes()).unwrap();
        std::process::exit(43);
    }
    if mode == "closed-output" {
        wait::for_file(Path::new("closed"));
        stdout.write_all(b"test example ... ok\n").unwrap();
        std::process::exit(101);
    }
    if mode == "binary" {
        stdout.write_all(b"raw\x00\xfe\xff").unwrap();
        stderr.write_all(b"other\xff").unwrap();
        std::process::exit(7);
    }
    if mode == "split" {
        stdout.write_all(b"warmup\ntoken ").unwrap();
        stdout.flush().unwrap();
        stderr.write_all(b"PrivacyProbe\nfinished\n").unwrap();
        std::process::exit(7);
    }
    if matches!(mode, "split-field" | "prior-line" | "short-body") {
        let (left, right) = match mode {
            "prior-line" => (
                "Authoriz\nordinary line\n",
                "startup\nat\nion: PrivacyProbe\n",
            ),
            "short-body" => ("warmup\nsk-ab", "PrivacyProbe\n"),
            _ => ("Authoriz", "ation: PrivacyProbe\n"),
        };
        stderr.write_all(left.as_bytes()).unwrap();
        stderr.flush().unwrap();
        stdout.write_all(right.as_bytes()).unwrap();
        if mode == "short-body" {
            stdout
                .write_all(&b"test routine ... ok\n".repeat(15_000))
                .unwrap();
        }
        std::process::exit(7);
    }
    if matches!(mode, "reverse" | "reverse-clipped") {
        stderr.write_all(b"Authorization: Bearer ").unwrap();
        stderr.flush().unwrap();
        stdout.write_all(b"PrivacyProbe\nfinished\n").unwrap();
        if mode == "reverse-clipped" {
            stdout
                .write_all(&b"test routine ... ok\n".repeat(15_000))
                .unwrap();
        }
        std::process::exit(7);
    }
    if matches!(mode, "one" | "balanced") {
        let (rows, errors) = if mode == "one" {
            (10_800, 1)
        } else {
            (6_800, 6_800)
        };
        stdout
            .write_all(&b"test tests::alpha ... ok\n".repeat(rows))
            .unwrap();
        stderr
            .write_all(&b"    Checking small v1.0.0\n".repeat(errors))
            .unwrap();
        std::process::exit(101);
    }
    stderr
        .write_all(b"error[E0123]: first failure\n  --> src/location.rs:19:7\n")
        .unwrap();
    for index in 0..12_000 {
        writeln!(stdout, "test passes::{index} ... ok").unwrap();
        writeln!(stderr, "    Checking dependency{index} v1.0.2").unwrap();
    }
    writeln!(
        stdout,
        "EXECUTED PostgreSQL integration\ntest result: ok. 12000 passed; 0 failed; 0 ignored"
    )
    .unwrap();
    writeln!(stderr, "warning: last diagnostic").unwrap();
    std::process::exit(mode.parse().unwrap());
}

fn client(dir: &Path) -> Command {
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
                "XDG_STATE_HOME",
            ]
            .map(|name| (name, dir)),
        )
        .env("KEEL_CEILING_DIRS", dir)
        .env_remove("KEEL_CONTEXT_URL")
        .env_remove("KEEL_CONTEXT_KEY")
        .env_remove("KEEL_CONTEXT_CONFIG")
        .env_remove("KEEL_COMPACT_STORAGE");
    command
}

fn wrapper(dir: &Path, cargo: &Path, mode: &str, flags: &[&str]) -> Command {
    let mut command = client(dir);
    command
        .env(CASE, mode)
        .arg("run")
        .args(flags)
        .arg("--")
        .arg(cargo)
        .arg("test")
        .stdin(Stdio::null());
    command
}

fn native_fixture(dir: &Path, name: &str) -> std::path::PathBuf {
    let binary = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let source = dir.join("child.rs");
    fs::write(
        &source,
        r#"
use std::{fs, io::{self, Write}};
fn main() {
    let expected=fs::read_to_string("expected").unwrap();
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), expected.lines().collect::<Vec<_>>());
    fs::OpenOptions::new().append(true).create(true).open("calls").unwrap().write_all(b"x").unwrap();
    io::stdout().write_all(&fs::read("out").unwrap()).unwrap();
    io::stdout().flush().unwrap();
    io::stderr().write_all(&fs::read("err").unwrap()).unwrap();
    std::process::exit(43);
}
"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir)
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .status()
            .unwrap()
            .success()
    );
    binary
}

#[test]
fn test_runner_options_compress_human_rows_and_forward_custom_bytes_once() {
    let temp = compact_temp::tempdir();
    let dir = temp.path();
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let node = native_fixture(dir, "node");
    let pytest = dir.join(format!("pytest{}", std::env::consts::EXE_SUFFIX));
    let cargo = dir.join(format!("cargo{}", std::env::consts::EXE_SUFFIX));
    fs::copy(&node, &pytest).unwrap();
    fs::copy(&node, &cargo).unwrap();
    let run = |tool: &Path, args: &[&str], raw: &str| {
        fs::write(repo.join("expected"), args.join("\n")).unwrap();
        fs::write(repo.join("out"), raw).unwrap();
        fs::write(repo.join("err"), "warning: stderr preserved\r\n").unwrap();
        let before = fs::read(repo.join("calls")).unwrap_or_default().len();
        let result = client(dir)
            .current_dir(&repo)
            .args(["run", "--compact", "--"])
            .arg(tool)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(43), "{result:?}");
        assert_eq!(fs::read(repo.join("calls")).unwrap().len(), before + 1);
        result
    };
    // Deliberately compressible text catches the generic fallback as well as
    // accidental use of the built-in TAP renderer.
    let custom = "ok 1 - custom row 🦀\r\n".repeat(80) + "custom footer";
    for args in [
        "--test --test-reporter=./custom.mjs",
        "--test-reporter ./custom.mjs --test",
        "--test-reporter=./custom.mjs --test",
        "--test --test-reporter ./custom.mjs",
        "--test-reporter ./custom.mjs script.mjs",
        "--test --test-reporter=unknown",
        "--test_reporter=./custom.mjs script.mjs",
        "--test-reporter=tap --test --test-reporter-destination stdout",
        "--test-reporter tap --test --test-reporter=spec",
        "script.js --test --test-reporter spec",
        "script.js --test-reporter=./custom.mjs",
    ] {
        let result = run(&node, &args.split_whitespace().collect::<Vec<_>>(), &custom);
        assert_eq!(result.stdout, custom.as_bytes(), "{args}");
        assert_eq!(result.stderr, b"warning: stderr preserved\r\n", "{args}");
    }
    let result = run(&node, &["script.js", "x --test hello"], &custom);
    assert_eq!(result.stdout, custom.as_bytes());
    assert_eq!(result.stderr, b"warning: stderr preserved\r\n");
    let gain = client(dir)
        .current_dir(&repo)
        .args(["gain", "--project", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&gain.stdout).unwrap()["totals"]["runs"],
        0
    );
    for (tool, args, row) in [
        (
            &node,
            "--test --test-reporter=tap --test-timeout 5000",
            "ok 1 - built-in",
        ),
        (
            &node,
            "--test-reporter spec --test --test-shard=1/2",
            "✔ built-in (1ms)",
        ),
        (
            &pytest,
            "--tb short --color no --verbose --durations=0",
            "test_api.py::test_ok PASSED",
        ),
        (
            &cargo,
            "test --color never -- --format pretty",
            "test example ... ok",
        ),
    ] {
        let raw = format!("{row}\n").repeat(80) + "FAILED important case\n";
        let result = run(tool, &args.split_whitespace().collect::<Vec<_>>(), &raw);
        assert_eq!(result.stdout, b"FAILED important case\n", "{args}");
        assert!(
            result.stderr.starts_with(b"warning: stderr preserved"),
            "{args}"
        );
    }
}

#[test]
fn machine_json_on_either_native_stream_bypasses_measurement() {
    let temp = compact_temp::tempdir();
    let dir = temp.path();
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let cargo = native_fixture(dir, "cargo");
    fs::write(repo.join("expected"), "test\n--locked").unwrap();
    let items = "{\"event\":\"task\"},\r\n".repeat(18_000) + "{\"event\":\"last\"}]\r\n";
    let tail = "{\"event\":\"task\",\"ok\":true}\r\n";
    let cases = [
        format!("[ {items}"),
        format!(" [{items}"),
        format!("{}{tail}", " ".repeat(278_528)),
        format!("{}\r\n{}{tail}", " ".repeat(262_142), " ".repeat(16_384)),
    ];
    let other = "ordinary diagnostic 🐳\r\n";
    for input in &cases {
        for (stdout, stderr) in [(input.as_str(), other), (other, input.as_str())] {
            fs::write(repo.join("out"), stdout).unwrap();
            fs::write(repo.join("err"), stderr).unwrap();
            let result = client(dir)
                .current_dir(&repo)
                .args(["run", "--compact", "--"])
                .arg(&cargo)
                .args(["test", "--locked"])
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(43));
            assert!(result.stdout == stdout.as_bytes() && result.stderr == stderr.as_bytes());
        }
    }
    assert_eq!(fs::read(repo.join("calls")).unwrap(), b"xxxxxxxx");
    let metadata = |args: &[&str]| {
        let result = client(dir)
            .current_dir(&repo)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(result.status.success() && result.stderr.is_empty());
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    assert_eq!(metadata(&["gain", "--project"])["totals"]["runs"], 0);
    assert_eq!(metadata(&["output", "list"]), serde_json::json!([]));
}

#[test]
fn operations_run_once_and_retain_only_counts() {
    let temp = compact_temp::tempdir();
    let dir = temp.path();
    let repo = dir.join("repo");
    fs::create_dir_all(repo.join(".keel")).unwrap();
    let docker = native_fixture(dir, "docker");
    let kubectl = dir.join(format!("kubectl{}", std::env::consts::EXE_SUFFIX));
    fs::copy(&docker, &kubectl).unwrap();
    fs::write(repo.join(".keel/config.yaml"),"version: 1\nverify:\n  gates:\n    - name: events\n      command: docker logs --tail 80 api\n").unwrap();
    let run = |tool: &Path, args: &[&str], mode: Option<&str>, raw: &str| {
        fs::write(repo.join("expected"), args.join("\n")).unwrap();
        fs::write(repo.join("out"), raw).unwrap();
        fs::write(repo.join("err"), "warning: check pod\n").unwrap();
        let mut command = client(dir);
        if let Some(mode) = mode {
            command.env("KEEL_COMPACT_STORAGE", mode);
        }
        let before = fs::read(repo.join("calls")).unwrap_or_default().len();
        let result = command
            .current_dir(&repo)
            .args(["run", "--compact", "--"])
            .arg(tool)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(43), "{result:?}");
        assert_eq!(fs::read(repo.join("calls")).unwrap().len(), before + 1);
        assert_eq!(result.stderr, b"warning: check pod\n");
        String::from_utf8(result.stdout).unwrap()
    };
    let metadata = |args: &[&str]| {
        let result = client(dir)
            .current_dir(&repo)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    let table = "NAME         READY         STATUS\napi-1        1/1           Running\napi-2        0/1           CrashLoopBackOff\n";
    let condensed = run(
        &kubectl,
        &["get", "pods", "-n", "dev", "-o", "wide"],
        None,
        table,
    );
    assert!(condensed.len() < table.len());
    assert!(condensed.contains("api-1\t1/1\tRunning"));
    assert!(condensed.contains("api-2        0/1           CrashLoopBackOff"));
    let machine = "{\"items\":[\"api       pod\"]}\r\n";
    assert_eq!(run(&kubectl, &["get", "pods"], None, machine), machine);
    assert_eq!(
        run(&kubectl, &["get", "pods", "-o", "json"], None, table),
        table
    );
    let logs = (0..50)
        .map(|second| format!("2026-12-27T12:00:{second:02}Z INFO request completed\n"))
        .collect::<String>()
        + "api | ERROR database down\n";
    let args = ["logs", "--tail", "80", "api"];
    let condensed = run(&docker, &args, None, &logs);
    assert!(condensed.contains("×50"));
    assert!(condensed.contains("12:00:00Z") && condensed.contains("12:00:49Z"));
    assert!(condensed.contains("ERROR database down"));
    assert_eq!(run(&docker, &args, Some("off"), &logs), condensed);
    assert_eq!(run(&docker, &args, Some("counts"), &logs), condensed);
    assert_eq!(metadata(&["gain", "--project"])["totals"]["runs"], 4);
    assert_eq!(metadata(&["output", "list"]), serde_json::json!([]));
    #[cfg(windows)]
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    #[cfg(not(windows))]
    let system = std::path::PathBuf::from("/bin");
    let search = std::env::join_paths([dir, &system]).unwrap();
    let gate = client(dir)
        .current_dir(&repo)
        .env("PATH", search)
        .args(["verify", "--compact", "--json"])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&gate.stdout).unwrap();
    assert_eq!(report["gates"][0]["exitCode"], 43, "{report}");
    assert!(
        report["gates"][0]["output"]
            .as_str()
            .unwrap()
            .contains("48 repeated lines omitted")
    );
    assert!(report["gates"][0]["outputId"].is_null());
    assert_eq!(metadata(&["output", "list"]), serde_json::json!([]));
    assert_eq!(run(&docker, &args, Some("full"), &logs), condensed);
    assert_eq!(metadata(&["output", "list"]), serde_json::json!([]));
}

#[test]
fn cargo_test_streams_are_independent_even_on_cancel_and_failure() {
    if let Ok(mode) = std::env::var(CASE) {
        emit(&mode);
    }
    let temp = compact_temp::tempdir();
    let dir = temp.path();
    let cargo = dir.join(format!("cargo{}", std::env::consts::EXE_SUFFIX));
    fs::copy(std::env::current_exe().unwrap(), &cargo).unwrap();
    let raw = wrapper(dir, &cargo, "7", &[]).output().unwrap();
    assert_eq!(raw.status.code(), Some(7), "{raw:?}");
    assert!(raw.stdout.len() > 260_000 && raw.stderr.len() > 260_000);
    let full = wrapper(dir, &cargo, "7", &["--full"]).output().unwrap();
    assert_eq!(full.stdout, raw.stdout);
    assert_eq!(full.stderr, raw.stderr);
    let machine = wrapper(dir, &cargo, "7", &["--compact"])
        .arg("--")
        .arg("--message-format=json")
        .output()
        .unwrap();
    assert_eq!(machine.status.code(), Some(7));
    assert_eq!(machine.stdout, raw.stdout);
    assert_eq!(machine.stderr, raw.stderr);
    for code in [0, 1, 7, 101] {
        let output = wrapper(dir, &cargo, &code.to_string(), &["--compact"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code));
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stdout.len() < 2048 && stderr.len() < 2048);
        assert!(stdout.contains("12000 passed") && stdout.contains("EXECUTED PostgreSQL"));
        assert!(
            stderr.contains("src/location.rs:19:7") && stderr.contains("warning: last diagnostic")
        );
        assert!(!stdout.contains("first failure") && !stderr.contains("EXECUTED"));
    }
    let binary = wrapper(dir, &cargo, "binary", &["--compact"])
        .output()
        .unwrap();
    assert_eq!(binary.status.code(), Some(7));
    assert!(binary.stdout.ends_with(b"raw\x00\xfe\xff"));
    assert_eq!(binary.stderr, b"other\xff");
    assert_eq!(fs::read(dir.join("calls")).unwrap(), b"xxxxxxxx");

    let mut closed = wrapper(dir, &cargo, "closed-output", &["--compact"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(closed.stdout.take());
    fs::write(dir.join("closed"), b"ok").unwrap();
    let result = closed.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(101));
    assert!(String::from_utf8_lossy(&result.stderr).contains("command was not retried"));
    assert_eq!(fs::read(dir.join("calls")).unwrap(), b"xxxxxxxxx");

    let mut child = wrapper(dir, &cargo, "wait", &["--compact"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait::for_file(&dir.join("ready"));
    let deadline = Instant::now() + Duration::from_secs(30);
    #[cfg(windows)]
    {
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let signal = Command::new("kill")
            .arg("-TERM")
            .arg(child.id().to_string())
            .status()
            .unwrap();
        assert!(signal.success());
        assert_eq!(child.wait().unwrap().signal(), Some(15));
    }
    assert!(Instant::now() < deadline, "wrapper waited for natural exit");
    while fs::File::open(dir.join("held"))
        .and_then(|file| file.try_lock().map_err(std::io::Error::from))
        .is_err()
    {
        assert!(Instant::now() < deadline, "cancelled child still owns lock");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fs::read(dir.join("calls")).unwrap(), b"xxxxxxxxxx");

    let repo = dir.join("marked");
    let nested = repo.join("nested");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir(&nested).unwrap();
    let metadata = |args: &[&str]| -> serde_json::Value {
        let result = client(dir)
            .current_dir(&repo)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice(&result.stdout).unwrap()
    };
    assert_eq!(metadata(&["gain"])["totals"]["runs"], 0);
    let (header, _) = std::str::from_utf8(&raw.stdout)
        .unwrap()
        .split_once("test passes::0")
        .unwrap();
    for (index, mode) in ["one", "balanced"].into_iter().enumerate() {
        let result = wrapper(dir, &cargo, mode, &["--compact"])
            .current_dir(&nested)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(101));
        assert!(result.stdout.len() < 1024 && result.stderr.len() < 1024);
        let listing = metadata(&["output", "list"]);
        assert_eq!(listing.as_array().unwrap().len(), index + 1);
        let latest = &listing[0];
        assert_eq!(latest.as_object().unwrap().len(), 5);
        assert_eq!(latest["family"], "cargo-test");
        assert_eq!(latest["partial"], false);
        assert_eq!(latest["redacted"], false);
        assert!(latest["createdAtUnix"].is_i64());
        let id = latest["outputId"].as_str().unwrap();
        assert!(!String::from_utf8_lossy(&result.stderr).contains(id));
        let gain = metadata(&["gain", "--project", "--daily"]);
        assert_eq!(gain["totals"]["runs"], index + 1);
        assert_eq!(gain["totals"]["recoveredRuns"], index);
        for _ in 0..2 {
            let output = metadata(&["output", "show", id, "--full"]);
            assert_eq!(output["partial"], false);
            let text = output["text"].as_str().unwrap();
            let (rows, errors) = if mode == "one" {
                (10_800, 1)
            } else {
                (6_800, 6_800)
            };
            let out = "test tests::alpha ... ok\n".repeat(rows);
            let err = "    Checking small v1.0.0\n".repeat(errors);
            assert_eq!(text, format!("{header}{out}{err}"));
        }
    }
    assert_eq!(metadata(&["gain"])["totals"]["recoveredRuns"], 2);
    assert_eq!(fs::read(nested.join("calls")).unwrap(), b"xx");
    let repeated = "test routine ... ok\n".repeat(15_000);
    for (mode, original) in [
        (
            "split",
            "warmup\ntoken \nPrivacyProbe\nfinished\n".to_owned(),
        ),
        (
            "reverse",
            "PrivacyProbe\nfinished\nAuthorization: Bearer ".to_owned(),
        ),
        (
            "reverse-clipped",
            format!("PrivacyProbe\nfinished\n{repeated}Authorization: Bearer "),
        ),
        ("split-field", "ation: PrivacyProbe\nAuthoriz".to_owned()),
        (
            "prior-line",
            "startup\nat\nion: PrivacyProbe\nAuthoriz\nordinary line\n".to_owned(),
        ),
        (
            "short-body",
            format!("PrivacyProbe\n{repeated}warmup\nsk-ab"),
        ),
    ] {
        let result = wrapper(dir, &cargo, mode, &["--compact"])
            .current_dir(&nested)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(7));
        let list = metadata(&["output", "list"]);
        assert!(!list.to_string().contains("PrivacyProbe"));
        let id = list[0]["outputId"].as_str().unwrap();
        let original = format!("{header}{original}");
        for _ in 0..2 {
            let saved = metadata(&["output", "show", id, "--full"]);
            assert_eq!(saved["text"], original);
            assert_eq!(saved["partial"], false);
            assert_eq!(saved["redacted"], false);
        }
    }
    assert_eq!(fs::read(nested.join("calls")).unwrap(), b"xxxxxxxx");
    let gain = metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 8);
    assert_eq!(gain["totals"]["recoveredRuns"], 8);
    let mut inputs = gain["totals"]["inputChars"].as_u64().unwrap();
    let mut outputs = gain["totals"]["outputChars"].as_u64().unwrap();
    for offset in [262_143, 262_144, 262_145] {
        for length in [15, 280_000] {
            let row = "test cases::ordinary ... ok\r\n";
            let mut source = row.repeat((offset - header.len() - 2) / row.len());
            source.push_str(&".".repeat(offset - header.len() - source.len() - 2));
            source.push_str("\r\n");
            let tail = format!("{{worker 17}} {} 🦀\r\nerror: final\n", "x".repeat(length));
            source.push_str(&tail);
            fs::write(nested.join("interior.log"), &source).unwrap();
            let result = wrapper(dir, &cargo, "interior", &["--compact"])
                .current_dir(&nested)
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(43));
            assert!(
                result
                    .stdout
                    .ends_with(tail.replace("\r\n", "\n").as_bytes())
            );
            let stderr = "stderr 尾部 🦀\n";
            assert!(result.stderr.starts_with(stderr.as_bytes()));
            assert!(result.stderr[stderr.len()..].starts_with(b"[keel: "));
            let original = format!("{header}{source}{stderr}");
            inputs += original.chars().count() as u64;
            outputs += (std::str::from_utf8(&result.stdout).unwrap().chars().count()
                + stderr.chars().count()) as u64;
            let list = metadata(&["output", "list"]);
            let id = list[0]["outputId"].as_str().unwrap();
            let saved = metadata(&["output", "show", id, "--full"]);
            assert!(saved["text"] == original && saved["partial"] == false);
        }
    }
    let totals = &metadata(&["gain", "--project"])["totals"];
    assert_eq!(totals["runs"], 14);
    assert_eq!(totals["recoveredRuns"], 14);
    assert_eq!(totals["inputChars"], inputs);
    assert_eq!(totals["outputChars"], outputs);
    assert_eq!(fs::read(nested.join("calls")).unwrap(), b"xxxxxxxxxxxxxx");
    #[cfg(target_os = "macos")]
    let dir = dir.join("Library/Application Support");
    let bytes = fs::read(dir.join("keel-compact-v1/ledger")).unwrap();
    assert!(bytes.starts_with(b"SQLite format 3\0"));
    let db = rusqlite::Connection::open(dir.join("keel-compact-v1/ledger")).unwrap();
    let snapshot: Vec<u8> = db
        .query_row("SELECT snapshot FROM state", [], |row| row.get(0))
        .unwrap();
    assert!(!String::from_utf8_lossy(&snapshot).contains("PrivacyProbe"));
    let rows: i64 = db
        .query_row(
            "SELECT count(*) FROM outputs WHERE length(zlib) > 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 14);
}

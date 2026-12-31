use serde_json::Value;
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn base(temp: &tempfile::TempDir) -> std::path::PathBuf {
    #[cfg(windows)]
    return dunce::canonicalize(temp.path()).unwrap();
    #[cfg(not(windows))]
    return fs::canonicalize(temp.path()).unwrap();
}

fn command(home: &Path, root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
    command
        .current_dir(root)
        .env("USERPROFILE", home)
        .env("HOME", home)
        .env("LOCALAPPDATA", home.join("state"))
        .env("APPDATA", home.join("appdata"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("KEEL_CEILING_DIRS", home.parent().unwrap())
        .env_remove("KEEL_CONTEXT_URL")
        .env_remove("KEEL_CONTEXT_KEY")
        .env_remove("KEEL_CONTEXT_CONFIG")
        .env_remove("KEEL_COMPACT_AUTO_SYNC")
        .env_remove("KEEL_COMPACT_STORAGE");
    command
}

#[test]
fn stdin_recovery_preserves_literal_names_values_and_failed_harness_output() {
    const FAILURE: &str = "KEEL_COMPACT_SYNTHETIC_FAILURE";
    if std::env::var_os(FAILURE).is_some() {
        panic!("synthetic failure: token=PrivacyProbe");
    }
    let temp = tempfile::tempdir().unwrap();
    let home = base(&temp).join("home");
    let repo = base(&temp).join("repo");
    fs::create_dir(&home).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let read = |args: &[&str]| -> Value {
        let result = command(&home, &repo)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(result.status.success());
        serde_json::from_slice(&result.stdout).unwrap()
    };
    let save = |family: &str, input: &str| {
        let mut child = command(&home, &repo)
            .args(["compact", "--format", family])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        let items = read(&["output", "list"]);
        assert!(!items.to_string().contains("PrivacyProbe"));
        items[0]["outputId"].as_str().unwrap().to_owned()
    };
    let prefix = "check_".to_owned() + &"ordered_".repeat(7);
    let mut names = (0..4)
        .map(|size| format!("{prefix}{}", &"xyz"[..size]))
        .collect::<Vec<_>>();
    names.extend([
        "key::round_trip".to_owned(),
        "test_credentials::valid_case".to_owned(),
        "authorization_is_optional".to_owned(),
        "x".repeat(64),
    ]);
    let location = "thread test panicked at src/sample.rs:51:12\r\n";
    let total = "test result: FAILED. 98 passed; 1 failed; 0 ignored\r\n";
    for name in &names {
        let input = format!(
            "\r\nrunning 99 tests\r\ntest helpers::tests::{name} ... ok\r\n{location}{total}"
        );
        let id = save("cargo-test", &input);
        let full = read(&["output", "show", &id, "--full"]);
        assert_eq!(full["partial"], false);
        assert_eq!(full["redacted"], false);
        assert_eq!(full["text"], input);
        assert_eq!(
            read(&["output", "show", &id, "--lines", "4:4"])["text"],
            location
        );
    }
    let labels = [
        "token\nPrivacyProbe",
        "tok\nen PrivacyProbe",
        "token \r\n  PrivacyProbe",
        "password \"PrivacyProbe\"",
        "DB_PASSWORD \"PrivacyProbe\"",
        "\"DB_PASSWORD\" \"PrivacyProbe\"",
        "SERVICE_DB_PASSWORD\r\n  'PrivacyProbe'",
        "db_pass\tPrivacyProbe",
        "service_token\tPrivacyProbe",
        "SESSION_TOKEN PrivacyProbe",
        "refreshToken \"PrivacyProbe\"",
        "dbPassword \"PrivacyProbe\"",
        "sessionSecret 'PrivacyProbe'",
        "serviceAccessToken\t\"PrivacyProbe\"",
        "test ordinary ... ok\nuserPassword \"PrivacyProbe\"",
        "client2Credentials \r\n  PrivacyProbe",
        "DBPassword PrivacyProbe",
        "DBP\r\n  assword \"PrivacyProbe\"",
        "queueAccessTo\r\nken PrivacyProbe",
        "fooaccessToken PrivacyProbe",
        "AWS_SECRET_ACCESS_KEY 'PrivacyProbe'",
        "test helpers::ordinary ... ok\nDB_PASSWORD \"PrivacyProbe\"",
        "TEAM_API_K\nEY 'PrivacyProbe'",
        "org.auth.private_key: PrivacyProbe",
        "X-Auth-Token: PrivacyProbe",
        "X-API-Key \"PrivacyProbe\"",
        "Proxy-Authorization: PrivacyProbe",
        "api_\r\nkey 'PrivacyProbe'",
        "argv: --anything PrivacyProbe",
        "test helpers::key::ghp_PrivacyProbe ... ok",
        "test helpers::tests::password=PrivacyProbe ... ok",
        "test helpers::tests::ok ... ok\nAutho\nrization: Bearer PrivacyProbe",
    ];
    for label in labels {
        let input = format!("warmup\n{label}\nfinished\n");
        let id = save("log", &input);
        for args in [vec![], vec!["--full"], vec!["--lines", "1:3"]] {
            let shown = read(&[&["output", "show", &id][..], &args].concat());
            assert!(shown["partial"] == false && shown["redacted"] == false);
            let expected = if args.starts_with(&["--lines"]) {
                input.split_inclusive('\n').take(3).collect::<String>()
            } else {
                input.clone()
            };
            assert_eq!(shown["text"], expected);
            let plain = command(&home, &repo)
                .args(["output", "show", &id])
                .args(args)
                .output()
                .unwrap();
            assert!(plain.status.success() && plain.stderr.is_empty());
            assert_eq!(plain.stdout, expected.as_bytes());
        }
    }
    let counts = read(&["gain", "--project"]);
    assert_eq!(counts["totals"]["runs"], names.len() + labels.len());
    assert_eq!(
        counts["totals"]["recoveredRuns"],
        names.len() + labels.len()
    );
    let control = "warmup\nTASK_PHASE \"ordinary\"\ncompass monkey bypass passenger\nfinished\n";
    let id = save("log", control);
    let shown = read(&["output", "show", &id, "--full"]);
    assert_eq!(shown["text"], control);
    assert_eq!(shown["partial"], false);
    assert_eq!(shown["redacted"], false);
    let failure = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "stdin_recovery_preserves_literal_names_values_and_failed_harness_output",
            "--color",
            "never",
        ])
        .current_dir(&repo)
        .env(FAILURE, "1")
        .output()
        .unwrap();
    assert_eq!(failure.status.code(), Some(101));
    let transcript = String::from_utf8(failure.stdout).unwrap();
    assert!(transcript.contains("synthetic failure: token=PrivacyProbe"));
    assert!(transcript.contains("test result: FAILED"));
    let id = save("cargo-test", &transcript);
    for _ in 0..2 {
        let full = read(&["output", "show", &id, "--full"]);
        assert_eq!(full["text"], transcript);
        assert!(full["partial"] == false && full["redacted"] == false);
    }
    let ledger = walkdir::WalkDir::new(&home)
        .into_iter()
        .flatten()
        .find(|file| file.file_name() == "ledger")
        .unwrap();
    let bytes = fs::read(ledger.path()).unwrap();
    assert!(bytes.starts_with(b"SQLite format 3\0"));
    let db = rusqlite::Connection::open(ledger.path()).unwrap();
    let snapshot: Vec<u8> = db
        .query_row("SELECT snapshot FROM state", [], |row| row.get(0))
        .unwrap();
    let stored: Value = serde_json::from_slice(&snapshot[65..]).unwrap();
    let last = stored["entries"].as_array().unwrap().last().unwrap();
    assert!(last.get("text").is_none());
    assert_eq!(last["payload"]["bytes"], transcript.len());
    let payload = ledger.path().with_file_name(format!("output-{id}.txt"));
    assert!(!payload.exists());
    let blob: Vec<u8> = db
        .query_row("SELECT zlib FROM outputs WHERE id=?1", [&id], |row| {
            row.get(0)
        })
        .unwrap();
    let mut original = Vec::new();
    std::io::copy(
        &mut flate2::read::ZlibDecoder::new(&blob[..]),
        &mut original,
    )
    .unwrap();
    assert_eq!(original, transcript.as_bytes());
    assert_eq!(last["id"], id);
    assert_eq!(
        read(&["gain", "--project"])["totals"]["recoveredRuns"],
        names.len() + labels.len() + 2
    );
}

#[test]
fn multi_megabyte_lines_and_json_survive_new_records_and_restart() {
    let temp = tempfile::tempdir().unwrap();
    let home = base(&temp).join("home");
    let repo = base(&temp).join("repo");
    fs::create_dir(&home).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    let metadata = |args: &[&str]| -> Value {
        let result = command(&home, &repo)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(result.status.success());
        serde_json::from_slice(&result.stdout).unwrap()
    };
    let mut saved = Vec::new();
    for (family, input) in [
        ("log", format!("{}\r\n末行 🦀\n", "x".repeat(4_300_000))),
        (
            "json",
            format!(
                "{{\"rows\":[\"{}\",\r\n\"final row\"]}}",
                "界".repeat(1_500_000)
            ),
        ),
    ] {
        let mut child = command(&home, &repo)
            .args(["compact", "--format", family])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        let result = std::thread::scope(|scope| {
            let bytes = input.as_bytes();
            scope.spawn(move || pipe.write_all(bytes).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(
            result.status.success()
                && !result.stdout.is_empty()
                && result.stdout.len() <= input.len()
        );
        let items = metadata(&["output", "list"]);
        assert_eq!(items[0]["partial"], false);
        saved.push((items[0]["outputId"].as_str().unwrap().to_owned(), input));
    }
    for (id, input) in saved {
        let tail = input.split_once('\n').unwrap().1;
        let range = metadata(&["output", "show", &id, "--lines", "2:2"]);
        assert_eq!(range["text"], tail);
        let full = command(&home, &repo)
            .args(["output", "show", &id, "--full"])
            .output()
            .unwrap();
        assert!(full.status.success() && full.stdout == input.as_bytes());
        let json = metadata(&["output", "show", &id, "--full"]);
        assert!(json["text"] == input && json["partial"] == false);
    }
    let gain = metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 2);
    assert_eq!(gain["totals"]["recoveredRuns"], 2);
}

#[test]
fn automatic_reports_only_registered_same_destination_without_waiting_for_http() {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let temp = tempfile::tempdir().unwrap();
    let home = base(&temp).join("home");
    fs::create_dir(&home).unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let roots = ["first", "second", "unknown", "other-key", "disabled"].map(|name| {
        let root = base(&temp).join(name);
        fs::create_dir_all(root.join(".git")).unwrap();
        root
    });
    let registered = roots.each_ref().map(|root| {
        let path = root.to_str().unwrap().replace('\\', "/");
        let key = format!("{:x}", Sha256::digest(path.as_bytes()));
        json!({"rootPath":path,"workspaceKey":key,"isWorktree":false})
    });
    let run = |index: usize, automatic: bool| {
        let mut cmd = command(&home, &roots[index]);
        cmd.args(["compact", "--format", "log"])
            .env("KEEL_CONTEXT_URL", &url)
            .env(
                "KEEL_CONTEXT_KEY",
                if index == 3 { "other" } else { "synthetic" },
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !automatic {
            fs::create_dir_all(roots[index].join(".keel")).unwrap();
            fs::write(
                roots[index].join(".keel/config.local.yaml"),
                "context:\n  compactAutoSync: false\n",
            )
            .unwrap();
        }
        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"PRIVATE_CANARY\n")
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success() && result.stderr.is_empty());
        assert_eq!(result.stdout, b"PRIVATE_CANARY\n");
    };
    for index in 1..roots.len() {
        run(index, false);
    }
    for root in &roots[1..4] {
        fs::write(root.join(".keel/config.local.yaml"), "context: {}\n").unwrap();
    }
    assert_eq!(
        server.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    let preview = |index: usize| {
        let result = command(&home, &roots[index])
            .args(["gain", "--sync", "--dry-run", "--json"])
            .env("KEEL_CONTEXT_URL", &url)
            .env("KEEL_CONTEXT_KEY", "synthetic")
            .output()
            .unwrap();
        assert!(result.status.success());
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    assert_eq!(preview(4)["autoSyncEnabled"], false);
    assert_eq!(preview(1)["autoSyncEnabled"], true);
    run(0, true);
    let mut seen = Vec::new();
    for request in 0..3 {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut socket = loop {
            match server.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => panic!("automatic request {request} missing"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut lines = (&mut reader)
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty());
        let route = lines.next().unwrap();
        let headers = lines.collect::<Vec<_>>().join("\n").to_ascii_lowercase();
        assert!(headers.contains("authorization: bearer synthetic"));
        let response = if request == 0 {
            assert_eq!(route, "GET /v1/workspaces HTTP/1.1");
            assert_eq!(preview(0)["sync"]["pendingRuns"], 1);
            json!({"items":[registered[0],registered[1],registered[3],registered[4]]})
        } else {
            assert_eq!(route, "POST /v1/compact/usage HTTP/1.1");
            let size = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap();
            let mut body = vec![0; size.parse().unwrap()];
            reader.read_exact(&mut body).unwrap();
            let snapshot: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(snapshot.as_object().unwrap().len(), 9);
            assert!(!snapshot.to_string().contains("PRIVATE_CANARY"));
            assert_eq!(snapshot["runs"], 1);
            seen.push(snapshot["workspaceKey"].clone());
            json!({"status":"applied","revision":1})
        }
        .to_string();
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}", response.len()).unwrap();
    }
    for index in [0, 1] {
        assert!(seen.contains(&registered[index]["workspaceKey"]));
        let deadline = Instant::now() + Duration::from_secs(30);
        while preview(index)["sync"]["remainingBuckets"] != 0 {
            assert!(Instant::now() < deadline, "bucket {index} not acknowledged");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    for index in [2, 4] {
        assert_eq!(preview(index)["sync"]["pendingRuns"], 1);
    }
    assert_eq!(preview(3)["sync"]["otherDestinationBuckets"], 1);
    assert_eq!(
        server.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn marked_project_preview_never_posts_or_creates_state() {
    let temp = tempfile::tempdir().unwrap();
    let home = base(&temp).join("home");
    let repo = base(&temp).join("repo");
    fs::create_dir(&home).unwrap();
    fs::create_dir_all(repo.join("nested")).unwrap();
    fs::create_dir(repo.join(".git")).unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    for args in [
        vec!["gain", "--daily", "--project", "--json"],
        vec!["gain", "--sync", "--dry-run", "--json"],
        vec!["--json", "gain", "--sync"],
    ] {
        let output = command(&home, &repo.join("nested"))
            .args(&args)
            .env(
                "KEEL_CONTEXT_URL",
                format!("http://{}", server.local_addr().unwrap()),
            )
            .env("KEEL_CONTEXT_KEY", "synthetic-secret")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["scope"], "current project");
        assert_eq!(result["rootFallback"], false);
        assert_eq!(result["totals"]["runs"], 0);
        assert!(result["totals"]["recoveryRate"].is_null());
        if args.contains(&"--sync") {
            assert_eq!(result["sync"]["configured"], true);
            assert_eq!(result["sync"]["attempted"], 0);
            assert_eq!(result["sync"]["dryRun"], args.contains(&"--dry-run"));
        } else {
            assert!(result.get("sync").is_none());
            assert!(result["daily"].as_object().unwrap().is_empty());
        }
        assert!(!result.to_string().contains("synthetic-secret"));
    }
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    assert_eq!(
        server.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn unmarked_home_ceiling_and_missing_config_do_not_send() {
    let temp = tempfile::tempdir().unwrap();
    let home = base(&temp).join("home");
    let child = home.join("nested");
    let root = base(&temp).join("private-project-name");
    fs::create_dir_all(home.join(".keel")).unwrap();
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(root.join(".keel")).unwrap();
    for directory in [&child, &home, &root] {
        let output = command(&home, directory)
            .args(["gain", "--sync"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("repository"));
    }
    fs::create_dir(home.join(".git")).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    for output in [
        command(&home, &child)
            .args(["gain", "--sync"])
            .output()
            .unwrap(),
        command(&home, &root)
            .env("KEEL_CEILING_DIRS", &root)
            .args(["gain", "--sync"])
            .output()
            .unwrap(),
        command(&home, &home)
            .args(["-C", ".", "gain", "--sync"])
            .output()
            .unwrap(),
    ] {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    let no_config = command(&home, &root)
        .args(["gain", "--sync", "--json"])
        .output()
        .unwrap();
    assert!(!no_config.status.success());
    assert!(!String::from_utf8_lossy(&no_config.stderr).contains("private-project-name"));
    assert!(!String::from_utf8_lossy(&no_config.stdout).contains("private-project-name"));
    assert!(!home.join("state").exists());
}

#[test]
fn invalid_id_or_range_never_opens_a_user_path() {
    let temp = tempfile::tempdir().unwrap();
    let home = base(&temp).join("home");
    let root = base(&temp).join("repo");
    fs::create_dir(&home).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("private-name"), "not an entry").unwrap();
    let valid = "00112233445566778899aabbccddeeff";
    for args in [
        vec!["output", "show", "private-name", "--full"],
        vec!["output", "show", "../private-name"],
        vec!["output", "show", valid, "--lines", "2:1"],
        vec!["output", "show", valid, "--lines", "1:2", "--full"],
        vec!["output", "show", valid],
        vec!["gain", "--dry-run"],
        vec!["gain", "--sync", "--linked"],
        vec!["gain", "--sync", "--repo", ".."],
    ] {
        let output = command(&home, &root).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!error.contains("private-name") && !error.contains("not an entry"));
    }
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
}

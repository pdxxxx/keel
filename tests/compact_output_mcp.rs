use chrono::{TimeDelta, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

struct Fixture {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
    sibling: PathBuf,
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":name,"arguments":arguments}})
}

fn catalog() -> Value {
    json!({"jsonrpc":"2.0","method":"tools/list"})
}

fn content(result: &Value) -> Value {
    assert_ne!(result["isError"], true);
    let message = result["content"][0]["text"].as_str().unwrap();
    assert!(message.chars().count() <= 16_000);
    serde_json::from_str(message).unwrap()
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let repo = base.join("repo 文");
        let home = base.join("home");
        let sibling = base.join("sibling");
        fs::create_dir_all(repo.join(".keel")).unwrap();
        fs::write(repo.join(".keel/config.yaml"), "version: 1\n").unwrap();
        fs::create_dir_all(sibling.join(".git")).unwrap();
        fs::create_dir_all(home.join(".keel")).unwrap();
        Self {
            _temp: temp,
            repo,
            home,
            sibling,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("config"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("LOCALAPPDATA", self.home.join("state"))
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("KEEL_CEILING_DIRS", self.repo.parent().unwrap())
            .env("KEEL_COMPACT_STORAGE", "full")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_COMPACT_MCP_OUTPUT");
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let result = self.command().args(args).arg("--json").output().unwrap();
        assert!(result.status.success());
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn save(&self, input: &str) -> String {
        let mut child = self
            .command()
            .args(["compact", "--format", "log"])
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
        self.json(&["output", "list"])[0]["outputId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn ledger(&self) -> PathBuf {
        walkdir::WalkDir::new(&self.home)
            .into_iter()
            .flatten()
            .find(|entry| entry.file_name() == "ledger")
            .unwrap()
            .into_path()
    }

    fn snapshot(&self) -> Value {
        serde_json::from_slice(&fs::read(self.ledger()).unwrap()[65..]).unwrap()
    }

    fn replace_snapshot(&self, version: u8, stored: &Value) {
        let body = serde_json::to_vec(stored).unwrap();
        let hash = Sha256::new()
            .chain_update([version])
            .chain_update(&body)
            .finalize();
        let mut bytes = vec![version];
        bytes.extend(format!("{hash:x}").as_bytes());
        bytes.extend(body);
        fs::write(self.ledger(), bytes).unwrap();
    }

    fn counters(&self, runs: u64, recovered: u64) {
        let ledger = self.snapshot();
        let records = ledger["buckets"].as_array().unwrap();
        let total = |field: &str| {
            records
                .iter()
                .map(|bucket| bucket["snapshot"][field].as_u64().unwrap())
                .sum::<u64>()
        };
        assert_eq!(total("runs"), runs);
        assert_eq!(total("recoveredRuns"), recovered);
        assert_eq!(total("revision"), runs + recovered);
    }

    fn server(&self) -> Command {
        let mut command = self.command();
        command
            .args(["mcp", "--lock-root", "--root"])
            .arg(&self.repo)
            .env("KEEL_COMPACT_MCP_OUTPUT", "1");
        command
    }
}

fn session(command: &mut Command, requests: Vec<Value>) -> Vec<Value> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut replies = Vec::new();
    for (index, mut request) in requests.into_iter().enumerate() {
        request["id"] = json!(index);
        writeln!(pipe, "{request}").unwrap();
        let mut line = String::new();
        if output.read_line(&mut line).unwrap() == 0 {
            drop(pipe);
            let result = child.wait_with_output().unwrap();
            panic!(
                "MCP closed during {request}: {:?} {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], index);
        replies.push(response["result"].clone());
    }
    drop(pipe);
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{:?}",
        result.stderr
    );
    replies
}

#[test]
fn tools_require_opt_in_explicit_marked_lock_and_payload_storage() {
    let fixture = Fixture::new();
    let id = fixture.save("synthetic private text");
    let mut unlocked = fixture.command();
    unlocked
        .args(["mcp", "--root"])
        .arg(&fixture.repo)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let mut implicit = fixture.command();
    implicit
        .args(["mcp", "--lock-root"])
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let mut unmarked = fixture.command();
    unmarked
        .args(["mcp", "--lock-root", "--root"])
        .arg(&fixture.home)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let mut desktop = fixture.command();
    desktop
        .args(["desktop", "serve", "--repo"])
        .arg(&fixture.repo)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    for server in [
        fixture.server().env_remove("KEEL_COMPACT_MCP_OUTPUT"),
        fixture.server().env("KEEL_COMPACT_MCP_OUTPUT", "true"),
        fixture.server().env("KEEL_COMPACT_STORAGE", "counts"),
        fixture.server().env("KEEL_COMPACT_STORAGE", "off"),
        &mut unlocked,
        &mut implicit,
        &mut unmarked,
        &mut desktop,
    ] {
        let replies = session(
            server,
            vec![
                catalog(),
                call("keel_output_list", json!({})),
                call("keel_output_show", json!({"id":id})),
                call("keel_output_expand", json!({"id":id,"lines":"1:1"})),
            ],
        );
        assert_eq!(replies[0]["tools"].as_array().unwrap().len(), 17);
        for reply in &replies[1..] {
            assert_eq!(reply["isError"], true);
            assert!(!reply.to_string().contains("synthetic"));
        }
    }
    fixture.counters(1, 0);
}

#[test]
fn malformed_requests_and_foreign_roots_are_closed_and_sanitized() {
    let fixture = Fixture::new();
    let id = fixture.save("synthetic private text");
    let nested = fixture.repo.join("nested");
    fs::create_dir_all(nested.join(".git")).unwrap();
    let mut requests = vec![
        call("keel_output_list", json!({"limit":51})),
        call("keel_output_list", json!({"limit":0})),
        call("keel_output_show", json!({"id":id,"full":true})),
        call("keel_output_show", json!({"id":id,"lines":"0:1"})),
        call("keel_output_show", json!({"id":"synthetic-key"})),
        call(
            "keel_output_show",
            json!({"id":id,"root":"/guest/synthetic"}),
        ),
        call("keel_output_list", json!({"root":fixture.sibling})),
        call("keel_output_list", json!({"root":nested})),
    ];
    for args in [
        json!({"id":id}),
        json!({"id":id, "errors":false}),
        json!({"id":id,"lines":"1:1","errors":true}),
        json!({"id":id,"match":"synthetic", "errors":true}),
        json!({"id":id,"match":""}),
        json!({"id":id,"file":"../synthetic"}),
        json!({"id":id,"match":"x".repeat(4097)}),
        json!({"id":id,"file":null}),
        json!({"id":id,"synthetic-key":true}),
    ] {
        requests.push(call("keel_output_expand", args));
    }
    for reply in session(&mut fixture.server(), requests) {
        assert_eq!(reply["isError"], true);
        let message = reply.to_string();
        assert!(
            !message.contains("synthetic")
                && !message.contains("keel-compact-v1")
                && !message.contains(&id)
        );
    }
    let mut other = fixture.command();
    other
        .args(["mcp", "--lock-root", "--root"])
        .arg(&fixture.sibling)
        .env("KEEL_COMPACT_MCP_OUTPUT", "1");
    let replies = session(
        &mut other,
        vec![
            call("keel_output_show", json!({"id":id})),
            call("keel_output_list", json!({})),
        ],
    );
    assert_eq!(replies[0]["isError"], true);
    assert_eq!(content(&replies[1])["items"], json!([]));
    fixture.counters(1, 0);
}

#[test]
fn bounded_reads_share_credit_and_cannot_execute_captured_commands() {
    let fixture = Fixture::new();
    fixture.save("unselected synthetic text");
    let input = format!(
        "echo synthetic > created.txt\r\nsrc/a.rs:2:[x].*界\r\nerror: final\n{}",
        "🦀\"".repeat(20_000)
    );
    let id = fixture.save(&input);
    let replies = session(
        &mut fixture.server(),
        vec![
            catalog(),
            call("keel_output_list", json!({"limit":1})),
            call("keel_output_expand", json!({"id":id,"match":"absent"})),
        ],
    );
    let tools = replies[0]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 20);
    assert!(
        tools[17..]
            .iter()
            .all(|tool| tool["inputSchema"]["additionalProperties"] == false)
    );
    let listed = content(&replies[1]);
    assert_eq!(listed["items"][0]["outputId"], id);
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["clipped"], true);
    assert!(!listed.to_string().contains("synthetic"));
    assert_eq!(content(&replies[2])["text"], "");
    fixture.counters(2, 0);
    for selector in [
        json!({"id":id,"file":"src/a.rs"}),
        json!({"id":id,"match":"[x].*"}),
        json!({"id":id,"lines":"2:2"}),
    ] {
        let reply = session(
            &mut fixture.server(),
            vec![call("keel_output_expand", selector)],
        );
        assert_eq!(content(&reply[0])["text"], "src/a.rs:2:[x].*界\r\n");
        fixture.counters(2, 1);
    }
    let replies = session(
        &mut fixture.server(),
        vec![
            call("keel_output_expand", json!({"id":id,"errors":true})),
            call(
                "keel_output_show",
                json!({"id":id,"root":fixture.repo,"lines":"2:3"}),
            ),
            call("keel_output_show", json!({"id":id})),
            call("keel_output_expand", json!({"id":id,"lines":"4:4"})),
        ],
    );
    assert_eq!(content(&replies[0])["text"], "error: final\n");
    assert_eq!(
        content(&replies[1])["text"],
        "src/a.rs:2:[x].*界\r\nerror: final\n"
    );
    assert_eq!(content(&replies[2])["preview"], true);
    assert_eq!(content(&replies[3])["clipped"], true);
    assert!(!fixture.repo.join("created.txt").exists());
    assert_eq!(
        fixture.json(&["output", "show", &id, "--full"])["text"],
        input
    );
    fixture.counters(2, 1);
}

#[test]
fn integrity_and_expiry_are_checked_before_any_selected_text_is_delivered() {
    let fixture = Fixture::new();
    let id = fixture.save("safe line\nsecret tail");
    let ledger = fixture.ledger();
    let path = ledger.with_file_name(format!("output-{id}.txt"));
    fs::write(&path, "safe line\nSECRET tail").unwrap();
    let request = call("keel_output_expand", json!({"id":id,"match":"safe"}));
    let check = || {
        let replies = session(&mut fixture.server(), vec![request.clone()]);
        assert_eq!(replies[0]["isError"], true);
        assert!(!replies[0].to_string().contains("safe line"));
        fixture.counters(1, 0);
    };
    check();
    fs::write(&path, "safe line\nsecret tail").unwrap();
    let mut stored = fixture.snapshot();
    let past = Utc::now() - TimeDelta::hours(25);
    stored["entries"][0]["created"] = json!(past.timestamp());
    stored["buckets"][0]["snapshot"]["day"] = json!(past.date_naive().to_string());
    fixture.replace_snapshot(5, &stored);
    check();
    assert!(fixture.snapshot()["entries"].as_array().unwrap().is_empty());
}

#[test]
fn legacy_inline_recovery_keeps_flags_and_prior_credit() {
    let fixture = Fixture::new();
    let id = fixture.save("legacy\r\nerror: end");
    let mut stored = fixture.snapshot();
    let capture = &mut stored["entries"][0];
    capture.as_object_mut().unwrap().remove("payload");
    capture["text"] = json!("legacy\r\nerror: end");
    capture["partial"] = json!(true);
    capture["redacted"] = json!(true);
    fixture.replace_snapshot(4, &stored);
    let request = call("keel_output_expand", json!({"id":id, "errors":true}));
    for _ in 0..2 {
        let replies = session(&mut fixture.server(), vec![request.clone()]);
        let result = content(&replies[0]);
        assert_eq!(result["text"], "error: end");
        assert_eq!(result["partial"], true);
        assert_eq!(result["redacted"], true);
        fixture.counters(1, 1);
    }
    assert_eq!(
        fixture.json(&["output", "show", &id, "--match", "legacy"])["text"],
        "legacy\r\n"
    );
    fixture.counters(1, 1);
}

#[test]
fn output_only_session_does_not_start_a_context_watch() {
    let fixture = Fixture::new();
    let id = fixture.save("sample");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    fs::write(fixture.repo.join(".keel/config.local.yaml"), format!("context: {{enabled: true, watch: true, url: 'http://{address}', key: synthetic-only}}\n")).unwrap();
    let mut process = fixture
        .server()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    let mut output = BufReader::new(process.stdout.take().unwrap());
    let mut request = call("keel_output_show", json!({"id":id}));
    request["id"] = json!(1);
    writeln!(input, "{request}").unwrap();
    let mut reply = String::new();
    output.read_line(&mut reply).unwrap();
    assert_eq!(
        content(&serde_json::from_str::<Value>(&reply).unwrap()["result"])["text"],
        "sample"
    );
    std::thread::sleep(std::time::Duration::from_millis(650));
    drop(input);
    assert!(process.wait().unwrap().success());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    fixture.counters(1, 1);
}

#[test]
fn simultaneous_cli_and_mcp_reads_commit_once() {
    let fixture = Fixture::new();
    let id = fixture.save("first\nselected\nlast");
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let request = call("keel_output_expand", json!({"id":id,"match":"selected"}));
                let replies = session(&mut fixture.server(), vec![request]);
                assert_eq!(content(&replies[0])["text"], "selected\n");
            });
            scope.spawn(|| {
                let result = fixture.json(&["output", "show", &id, "--lines", "2:2"]);
                assert_eq!(result["text"], "selected\n");
            });
        }
    });
    fixture.counters(1, 1);
}

#[test]
fn cancellation_and_broken_stdio_do_not_acknowledge_recovery() {
    let fixture = Fixture::new();
    let id = fixture.save(&"line\n".repeat(40_000));
    let mut request = call("keel_output_show", json!({"id":id}));
    request["id"] = json!(1);
    let cancelled =
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}});
    let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
    for cancel in [true, false] {
        let mut child = fixture
            .server()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        if cancel {
            writeln!(pipe, "{request}\n{cancelled}\n{ping}").unwrap();
        } else {
            drop(child.stdout.take());
            writeln!(pipe, "{request}").unwrap();
        }
        drop(pipe);
        let result = child.wait_with_output().unwrap();
        if cancel {
            let response: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(response["id"], 2);
        }
        fixture.counters(1, 0);
    }
}

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    process::{Command, Output, Stdio},
    thread,
    time::Duration,
};
use tempfile::TempDir;

const SEARCH: &[&str] = &["code", "search", "needle", "--no-sync"];
const HEADER: &str = "X-Keel-Request-Id";
const SENTINEL: &str = "keel-secret-sentinel";

struct Fixture {
    root: TempDir,
    home: TempDir,
    address: SocketAddr,
}

impl Fixture {
    fn new(address: SocketAddr) -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join(".keel")).unwrap();
        fs::write(root.path().join(".keel/config.yaml"), "version: 1\n").unwrap();
        fs::write(root.path().join("file.rs"), "fn needle() {}\n").unwrap();
        let fixture = Self {
            root,
            home: tempfile::tempdir().unwrap(),
            address,
        };
        fixture.configure("http", 10_000);
        fixture
    }

    fn configure(&self, scheme: &str, timeout: u64) {
        fs::write(
            self.root.path().join(".keel/config.local.yaml"),
            format!(
                "context:\n  url: {scheme}://{}\n  key: {SENTINEL}\n  watch: false\n  syncMem: off\n  timeoutMs: {timeout}\n",
                self.address
            ),
        )
        .unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        let home = self.home.path();
        command
            .current_dir(self.root.path())
            .arg("--json")
            .args(args)
            .env("PATH", home)
            .env("USERPROFILE", home)
            .env("HOME", home)
            .env("APPDATA", home)
            .env("LOCALAPPDATA", home)
            .env("XDG_CACHE_HOME", home)
            .env("KEEL_COMPACT_STORAGE", "off")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_CONFIG");
        command
    }

    fn output(&self, args: &[&str]) -> Output {
        let output = self.command(args).output().unwrap();
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains(SENTINEL) && !text.contains(&self.address.to_string()));
        }
        output
    }

    fn run(&self, args: &[&str]) -> Value {
        let output = self.output(args);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn mcp(&self) -> Value {
        let mut child = self
            .command(&["mcp", "--lock-root"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let frame = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"keel_code_search","arguments":{"query":"needle","noSync":true}
        }});
        writeln!(child.stdin.as_mut().unwrap(), "{frame}").unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert!(!line.contains(SENTINEL));
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_ne!(reply["result"]["isError"], true);
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}

struct Request {
    route: String,
    id: Option<String>,
    body: Value,
}

impl Request {
    fn read(socket: &TcpStream) -> Self {
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let route = line.split_whitespace().nth(1).unwrap().to_owned();
        let mut id = None;
        let mut length = 0;
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            if name.eq_ignore_ascii_case(HEADER) {
                assert!(id.replace(value.trim().to_owned()).is_none());
            } else if name.eq_ignore_ascii_case("Content-Length") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        let body = serde_json::from_slice(&bytes).unwrap();
        Self { route, id, body }
    }

    fn id(&self) -> &str {
        assert_eq!(self.route, "/v1/retrieve");
        let id = self.id.as_deref().unwrap();
        assert_eq!(id.len(), 32);
        assert!(
            id.bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        id
    }
}

fn reply(mut socket: TcpStream, status: u16, headers: &str, body: Value) {
    let body = body.to_string();
    let _ = write!(
        socket,
        "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    );
}

fn serve(
    handler: impl Fn(usize, &Request, TcpStream) + Send + 'static,
    run: impl FnOnce(&Fixture),
) -> Vec<Request> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        for socket in listener.incoming() {
            let socket = socket.unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            if socket.peek(&mut [0]).unwrap() == 0 {
                break;
            }
            let request = Request::read(&socket);
            handler(requests.len(), &request, socket);
            requests.push(request);
        }
        requests
    });
    run(&Fixture::new(address));
    drop(TcpStream::connect(address).unwrap());
    server.join().unwrap()
}

#[test]
fn cli_and_mcp_share_safe_diagnostics_and_keep_indexing_evidence() {
    let requests = serve(
        |_, request, socket| {
            let id = request.id();
            let stages =
                json!([{"stage":"planner","outcome":"ok"},{"stage":"recall","outcome":"degraded"}]);
            let issues = json!([
                {"source":"baseline","reason":"database_error","message":SENTINEL},
                {"source":SENTINEL,"reason":"database_timeout"},
                {"source":"symbol","reason":SENTINEL},
                {"source":"baseline","reason":"database_error"},
                {"source":"graph","reason":"search_timeout"},
                {"source":"metadata","reason":"database_timeout"},
                {"source":"expansion","reason":"llm_capacity"}, null
            ]);
            reply(
                socket,
                200,
                &format!("{HEADER}: {id}\r\n"),
                json!({
                    "mode":"semantic","hits":[],"freshness":"indexing","indexingPending":2,
                    "recallIssues":issues,"stageOutcomes":stages,"degradedReason":"database_error",
                    "transport":{"requestId":SENTINEL},"requestId":SENTINEL
                }),
            );
        },
        |fixture| {
            let cli = fixture.run(SEARCH);
            let mcp = fixture.mcp();
            for result in [&cli, &mcp] {
                assert_eq!(result["freshness"], "indexing");
                assert_eq!(result["hits"][0]["path"], "file.rs");
                assert_eq!(result["degradedReason"], "database_error");
                assert_eq!(result["stageOutcomes"][0]["stage"], "planner");
                assert_eq!(result["stageOutcomes"][1]["stage"], "recall");
                assert_eq!(
                    result["recallIssues"],
                    json!([
                        {"source":"baseline","reason":"database_error"},
                        {"source":"graph","reason":"search_timeout"},
                        {"source":"metadata","reason":"database_timeout"}
                    ])
                );
                assert_eq!(result["transport"]["attempts"], 1);
                assert_eq!(result["transport"]["requestIdConfirmed"], true);
                assert_eq!(result["transport"].get("reason"), Some(&Value::Null));
                let timings = &result["clientTimingsMs"];
                assert!(
                    timings["retrieveMs"].as_u64().unwrap() <= timings["totalMs"].as_u64().unwrap()
                );
            }
            assert_eq!(cli["hits"], mcp["hits"]);
            assert_ne!(cli["transport"]["requestId"], mcp["transport"]["requestId"]);
        },
    );
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body, requests[1].body);
    assert_eq!(requests[0].body["scope"], "code");
    assert_eq!(requests[0].body["mode"], "auto");
    assert_eq!(requests[0].body["query"], "needle");
    assert_eq!(requests[0].body.as_object().unwrap().len(), 6);
}

#[test]
fn only_one_exact_echo_confirms_the_local_id_and_budget_favors_hits() {
    let mut results = Vec::new();
    let requests = serve(
        |index, request, socket| {
            let id = request.id();
            let headers = match index {
                0 => String::new(),
                1 => format!("{HEADER}: {}\r\n", "f".repeat(32)),
                2 => format!("{HEADER}: {id}\r\nx-keel-request-id: {id}\r\n"),
                3 => format!("{HEADER}: {id},{SENTINEL}\r\n"),
                4 => format!("{HEADER}: {}\r\n", "A".repeat(32)),
                _ => format!("{HEADER}: {id}\r\n"),
            };
            let mut body = json!({"hits":[],"mode":"lexical"});
            if index >= 5 {
                body["recallIssues"] = json!([{"source":"hydration","reason":"database_error"}]);
            }
            reply(socket, 200, &headers, body);
        },
        |fixture| {
            for _ in 0..6 {
                results.push(fixture.run(SEARCH));
            }
            let mut minimal = results[5].clone();
            for field in ["transport", "clientTimingsMs", "recallIssues"] {
                minimal.as_object_mut().unwrap().remove(field);
            }
            let budget = minimal.to_string().chars().count();
            let small = fixture.run(&[
                "code",
                "search",
                "needle",
                "--no-sync",
                "--max-chars",
                &budget.to_string(),
            ]);
            assert!(small.to_string().chars().count() <= budget);
            assert_eq!(small["hits"], minimal["hits"]);
            assert_eq!(small["truncated"], true);
            assert!(small.get("transport").is_none());
            assert!(small.get("recallIssues").is_none());
        },
    );
    assert_eq!(requests.len(), 7);
    for (index, result) in results.iter().enumerate() {
        assert_eq!(result["transport"]["requestId"], requests[index].id());
        assert_eq!(result["transport"]["requestIdConfirmed"], index == 5);
        assert_eq!(result["transport"]["attempts"], 1);
    }
}

#[test]
fn auth_rate_limit_provider_and_database_failures_are_never_replayed() {
    const CASES: &[(u16, &str)] = &[
        (401, "unauthorized"),
        (403, "workspace_forbidden"),
        (400, "invalid_scope"),
        (429, "llm_capacity"),
        (504, "llm_timeout"),
        (408, "search_timeout"),
        (500, "database_error"),
        (504, "database_timeout"),
        (503, SENTINEL),
    ];
    let requests = serve(
        |index, request, socket| {
            let (status, code) = CASES[index];
            let id = request.id();
            reply(
                socket,
                status,
                &format!("{HEADER}: {id}\r\n"),
                json!({"error":{"code":code,"message":SENTINEL}}),
            );
        },
        |fixture| {
            for &(status, code) in CASES {
                if matches!(status, 400 | 401 | 403) {
                    let output = fixture.output(SEARCH);
                    assert!(!output.status.success());
                    assert!(
                        String::from_utf8_lossy(&output.stderr)
                            .contains(&format!("HTTP status {status}"))
                    );
                    assert!(!String::from_utf8_lossy(&output.stdout).contains("needle"));
                    continue;
                }
                let result = fixture.run(SEARCH);
                assert_eq!(result["mode"], "local");
                assert_eq!(result["transport"]["attempts"], 1);
                assert_eq!(result["transport"]["reason"], "server_unavailable");
                assert_eq!(result["transport"]["requestIdConfirmed"], true);
                assert_eq!(
                    result["degradedReason"],
                    if status == 503 {
                        "remote_unavailable"
                    } else {
                        code
                    }
                );
            }
        },
    );
    assert_eq!(requests.len(), CASES.len());
}

#[test]
fn ambiguous_eof_and_response_timeouts_never_repeat_the_body() {
    let requests = serve(
        |index, request, mut socket| {
            let id = request.id();
            match index {
                0 => return,
                1 => {}
                2 => write!(
                    socket,
                    "HTTP/1.1 200 OK\r\n{HEADER}: {id}\r\nContent-Length: 12\r\n\r\n{{"
                )
                .unwrap(),
                _ => panic!("unexpected replay"),
            }
            thread::sleep(Duration::from_millis(400));
        },
        |fixture| {
            fixture.configure("http", 300);
            for index in 0..3 {
                let result = fixture.run(SEARCH);
                let trace = &result["transport"];
                assert_eq!(trace["attempts"], 1);
                assert_eq!(trace["requestIdConfirmed"], index == 2);
                assert_eq!(result["degradedReason"], "remote_unavailable");
                assert_eq!(result["hits"][0]["path"], "file.rs");
                if index == 0 {
                    assert!(matches!(
                        trace["reason"].as_str(),
                        Some("network_error" | "connection_reset")
                    ));
                } else {
                    assert_eq!(trace["reason"], "response_timeout");
                }
            }
        },
    );
    assert_eq!(requests.len(), 3);
}

#[test]
fn rebase_shares_one_id_and_the_original_deadline_with_at_most_two_posts() {
    let requests = serve(
        |index, request, socket| {
            let headers = request
                .id
                .as_ref()
                .map(|id| format!("{HEADER}: {id}\r\n"))
                .unwrap_or_default();
            match index {
                0 => reply(
                    socket,
                    200,
                    "",
                    json!({"snapshotId":"old","missingBlobs":[]}),
                ),
                1 | 3 => {
                    if index == 3 {
                        thread::sleep(Duration::from_millis(400));
                    }
                    reply(socket, 400, &headers, json!({"error":"invalid_snapshot"}));
                }
                2 => reply(socket, 200, "", json!({"mode":"lexical","hits":[]})),
                4 => {
                    thread::sleep(Duration::from_millis(400));
                    reply(socket, 200, &headers, json!({"mode":"semantic","hits":[]}));
                }
                _ => panic!("third attempt"),
            }
        },
        |fixture| {
            fixture.run(&["index", "sync", "--code-only"]);
            let result = fixture.run(SEARCH);
            assert_eq!(result["snapshotRebased"], true);
            assert_eq!(result["transport"]["attempts"], 2);
            assert_eq!(result["transport"]["requestIdConfirmed"], false);
            assert_eq!(result["transport"]["reason"], Value::Null);
            fixture.configure("http", 600);
            let clipped = fixture.run(SEARCH);
            assert_eq!(clipped["mode"], "local");
            assert_eq!(clipped["transport"]["attempts"], 2);
            assert_eq!(clipped["transport"]["reason"], "response_timeout");
            assert!(clipped["clientTimingsMs"]["retrieveMs"].as_u64().unwrap() >= 400);
        },
    );
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[0].route, "/v1/sync/diff");
    assert!(requests[0].id.is_none());
    for pair in requests[1..].as_chunks::<2>().0 {
        assert_eq!(pair[0].id(), pair[1].id());
        let mut expected = pair[0].body.clone();
        assert_eq!(expected["targets"][0]["snapshotId"], "old");
        expected["targets"][0]["snapshotId"] = Value::Null;
        assert_eq!(expected, pair[1].body);
    }
    assert_ne!(requests[1].id(), requests[3].id());
}

#[test]
fn cold_sync_time_stays_out_of_retrieval_and_can_exhaust_the_budget() {
    for timeout in [2_000, 120] {
        let requests = serve(
            |index, _, socket| match index {
                0 => {
                    thread::sleep(Duration::from_millis(220));
                    reply(
                        socket,
                        200,
                        "",
                        json!({"snapshotId":"new","missingBlobs":[]}),
                    );
                }
                1 => reply(socket, 200, "", json!({"mode":"lexical","hits":[]})),
                _ => panic!("unexpected replay"),
            },
            |fixture| {
                fixture.configure("http", timeout);
                let result = fixture.run(&["code", "search", "needle"]);
                let timings = &result["clientTimingsMs"];
                if timeout == 120 {
                    assert_eq!(result["transport"]["attempts"], 0);
                    assert_eq!(result["transport"]["reason"], "deadline_exceeded");
                    assert_eq!(timings["retrieveMs"], 0);
                    assert_eq!(result["hits"][0]["path"], "file.rs");
                } else {
                    assert_eq!(result["transport"]["attempts"], 1);
                    assert!(timings["syncMs"].as_u64().unwrap() >= 200);
                    assert!(
                        timings["totalMs"].as_u64().unwrap()
                            >= timings["retrieveMs"].as_u64().unwrap() + 200
                    );
                }
            },
        );
        assert_eq!(requests[0].route, "/v1/sync/diff");
        assert!(requests[0].id.is_none());
        assert_eq!(requests.len(), if timeout == 120 { 1 } else { 2 });
    }
}

#[test]
fn cancellation_before_snapshot_repair_suppresses_the_followup() {
    let (arrived, started) = std::sync::mpsc::channel();
    let (release, ready) = std::sync::mpsc::channel();
    let requests = serve(
        move |index, _, socket| match index {
            0 => reply(
                socket,
                200,
                "",
                json!({"snapshotId":"old","missingBlobs":[]}),
            ),
            1 => {
                arrived.send(()).unwrap();
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                reply(socket, 400, "", json!({"error":"invalid_snapshot"}));
            }
            2 => reply(socket, 200, "", json!({"hits":[],"mode":"semantic"})),
            _ => panic!("unexpected replay"),
        },
        |fixture| {
            fixture.run(&["index", "sync", "--code-only"]);
            let mut child = fixture
                .command(&["mcp", "--lock-root"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let input = child.stdin.as_mut().unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            let mut frame = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name":"keel_code_search","arguments":{"query":"needle","noSync":true}
            }});
            writeln!(input, "{frame}").unwrap();
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}});
            let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
            writeln!(input, "{cancel}\n{ping}").unwrap();
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["id"], 2);
            release.send(()).unwrap();
            frame["id"] = json!(3);
            writeln!(input, "{frame}").unwrap();
            line.clear();
            output.read_line(&mut line).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["id"], 3);
            assert!(child.wait().unwrap().success());
        },
    );
    assert_eq!(requests.len(), 3);
    assert_ne!(requests[1].id(), requests[2].id());
    assert_eq!(requests[2].body["targets"][0]["snapshotId"], "old");
}

#[test]
fn memory_and_uncertain_sync_writes_have_no_correlation_or_retry() {
    let requests = serve(
        |index, _, socket| match index {
            0 => reply(socket, 200, "", json!({"mode":"semantic","hits":[]})),
            1 => drop(socket),
            _ => panic!("unexpected replay"),
        },
        |fixture| {
            let memory = fixture.run(&["mem", "search", "needle", "--semantic", "--no-sync"]);
            assert!(memory.get("transport").is_none());
            assert!(
                !fixture
                    .output(&["index", "sync", "--code-only"])
                    .status
                    .success()
            );
        },
    );
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body["scope"], "mem");
    assert_eq!(requests[1].route, "/v1/sync/diff");
    assert!(requests.iter().all(|request| request.id.is_none()));
}

#[test]
fn a_refused_rebase_cannot_consume_a_third_attempt() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fixture = Fixture::new(listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        assert_eq!(Request::read(&socket).route, "/v1/sync/diff");
        reply(
            socket,
            200,
            "",
            json!({"snapshotId":"old","missingBlobs":[]}),
        );
        let (socket, _) = listener.accept().unwrap();
        drop(listener);
        let request = Request::read(&socket);
        assert_eq!(request.body["targets"][0]["snapshotId"], "old");
        reply(socket, 400, "", json!({"error":"invalid_snapshot"}));
        request
    });
    fixture.run(&["index", "sync", "--code-only"]);
    let result = fixture.run(SEARCH);
    assert_eq!(
        result["transport"]["requestId"],
        server.join().unwrap().id()
    );
    assert_eq!(result["transport"]["attempts"], 2);
    assert_eq!(result["transport"]["reason"], "connection_refused");
    assert_eq!(result["mode"], "local");
}

#[test]
fn refused_connection_uses_both_attempts_only_when_time_remains() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fixture = Fixture::new(listener.local_addr().unwrap());
    drop(listener);
    let result = fixture.run(SEARCH);
    assert_eq!(result["transport"]["attempts"], 2);
    assert_eq!(result["transport"]["reason"], "connection_refused");
    assert_eq!(result["transport"]["requestIdConfirmed"], false);
    assert_eq!(result["degradedReason"], "remote_unavailable");
}

#[test]
fn tls_rejection_is_not_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fixture = Fixture::new(listener.local_addr().unwrap());
    fixture.configure("https", 1500);
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut header = [0; 5];
        socket.read_exact(&mut header).unwrap();
        assert_eq!(header[0], 22);
        let length = u16::from_be_bytes([header[3], header[4]]);
        socket
            .read_exact(&mut vec![0; usize::from(length)])
            .unwrap();
        socket.write_all(&[21, 3, 3, 0, 2, 2, 40]).unwrap();
    });
    let result = fixture.run(SEARCH);
    server.join().unwrap();
    assert_eq!(result["transport"]["reason"], "tls_failure");
    assert_eq!(result["transport"]["attempts"], 1);
}

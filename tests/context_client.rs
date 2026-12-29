use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use tempfile::TempDir;

#[path = "support/context_hub.rs"]
mod hub;
#[path = "support/worktree_lifecycle.rs"]
mod worktree_lifecycle;

const BIN: &str = env!("CARGO_BIN_EXE_keel");
// Allow slow process startup, but keep watch assertions below the 30s rescan.
const WAIT: Duration = Duration::from_secs(20);

struct Fixture {
    temp: TempDir,
    root: PathBuf,
    home: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(root.join(".keel/rules")).unwrap();
        fs::create_dir_all(root.join(".keel/tasks")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(root.join(".keel/config.yaml"), "version: 1\n").unwrap();
        Self { temp, root, home }
    }
    fn command(&self) -> Command {
        self.command_with_json(true)
    }
    fn command_with_json(&self, json: bool) -> Command {
        let mut command = Command::new(BIN);
        if json {
            command.arg("--json");
        }
        command
            .current_dir(&self.root)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("appdata"))
            .env("LOCALAPPDATA", self.home.join("cache"))
            .env("XDG_CACHE_HOME", self.home.join("cache"));
        // Avoid spending the 400ms search catch-up budget launching Git
        // just to discover an unversioned fixture. Worktree tests use Git.
        if !self.root.join(".git").exists() {
            command.env("PATH", &self.home);
        }
        for name in [
            "KEEL_CONTEXT_URL",
            "KEEL_CONTEXT_KEY",
            "KEEL_CONTEXT_CONFIG",
            "KEEL_MEM_DIRS",
            "KEEL_CEILING_DIRS",
            "CODEX_THREAD_ID",
            "CLAUDE_SESSION_ID",
            "KEEL_MEM_EXCLUDE_SESSION",
        ] {
            command.env_remove(name);
        }
        command
    }
    fn run(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().unwrap();
        parse(output)
    }
    fn configure(&self, server: &Server, fields: &str) {
        fs::write(
            self.root.join(".keel/config.local.yaml"),
            format!(
                "context:\n  url: {}\n  key: test-key\n  watch: false\n  timeoutMs: 30000\n{fields}",
                server.url
            ),
        )
        .unwrap();
    }
    fn codex(&self, name: &str, cwd: Option<&Path>, text: &str) {
        let directory = self.home.join(".codex/sessions");
        fs::create_dir_all(&directory).unwrap();
        let mut lines = String::new();
        if let Some(cwd) = cwd {
            lines.push_str(&format!(
                "{}\n",
                json!({"type":"session_meta","payload":{"cwd":cwd}})
            ));
        }
        lines.push_str(&format!("{}\n", json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":text}]}})));
        fs::write(directory.join(format!("{name}.jsonl")), lines).unwrap();
    }
}

fn parse(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[derive(Clone)]
struct Request {
    route: String,
    headers: String,
    body: Value,
}
struct Server {
    url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    hits: Arc<Mutex<Vec<Value>>>,
    timings_ms: Arc<Mutex<Option<Value>>>,
    diff_responses: Arc<Mutex<VecDeque<(u16, Value)>>>,
    retrieve_responses: Arc<Mutex<VecDeque<(u16, Value)>>>,
    upload_responses: Arc<Mutex<VecDeque<(u16, Value)>>>,
    workspaces: Arc<Mutex<Vec<Value>>>,
    list_status: Arc<Mutex<u16>>,
    prune_conflict: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    job: Option<thread::JoinHandle<()>>,
}

#[test]
fn mcp_watch_debounces_edits_and_does_not_block_ping() {
    use std::sync::mpsc;
    use std::time::Instant;
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    fixture.codex("watched", Some(&fixture.root), "watch initial memory");
    let config = fixture.root.join(".keel/config.local.yaml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("watch: false", "watch: true"),
    )
    .unwrap();
    let source = fixture.root.join("live.rs");
    fs::write(&source, "initial\n").unwrap();
    let mut child = fixture
        .command()
        .args(["mcp", "--lock-root"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (sent, received) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if sent.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + WAIT;
    while !server
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|request| request.route == "/v1/sync/mem")
    {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("watch failed initial sync");
        }
        thread::sleep(Duration::from_millis(20));
    }
    fs::write(&source, "changed\n").unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":99,"method":"ping"})
    )
    .unwrap();
    stdin.flush().unwrap();
    let response = received.recv_timeout(WAIT).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&response).unwrap()["id"], 99);
    let wanted = format!("{:x}", Sha256::digest(b"changed\n"));
    let deadline = Instant::now() + WAIT;
    loop {
        if server.requests.lock().unwrap().iter().any(|request| {
            request.route == "/v1/sync/diff"
                && request.body["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|file| file["blobHash"] == wanted)
        }) {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("watch failed incremental sync");
        }
        thread::sleep(Duration::from_millis(20));
    }
    writeln!(fs::OpenOptions::new().append(true).open(fixture.home.join(".codex/sessions/watched.jsonl")).unwrap(), "{}", json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"watch second memory"}]}})).unwrap();
    let deadline = Instant::now() + WAIT;
    while !server.requests.lock().unwrap().iter().any(|request| {
        request.route == "/v1/sync/mem" && request.body.to_string().contains("watch second memory")
    }) {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("watch failed external transcript tail");
        }
        thread::sleep(Duration::from_millis(20));
    }
    drop(stdin);
    let deadline = Instant::now() + WAIT;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("watch failed clean shutdown");
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(child.wait().unwrap().success());
    reader.join().unwrap();
}
impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let hits = Arc::new(Mutex::new(Vec::new()));
        let timings_ms = Arc::new(Mutex::new(None::<Value>));
        let diff_responses = Arc::new(Mutex::new(VecDeque::<(u16, Value)>::new()));
        let workspaces = Arc::new(Mutex::new(Vec::<Value>::new()));
        let list_status = Arc::new(Mutex::new(200_u16));
        let reply_workspaces = workspaces.clone();
        let reply_list_status = list_status.clone();
        let prune_conflict = Arc::new(AtomicBool::new(false));
        let conflict = prune_conflict.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let captured = requests.clone();
        let reply_hits = hits.clone();
        let reply_timings = timings_ms.clone();
        let reply_diff = diff_responses.clone();
        let retrieve_responses = Arc::new(Mutex::new(VecDeque::<(u16, Value)>::new()));
        let reply_retrieve = retrieve_responses.clone();
        let upload_responses = Arc::new(Mutex::new(VecDeque::<(u16, Value)>::new()));
        let reply_upload = upload_responses.clone();
        let stopped = stop.clone();
        let job = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(WAIT)).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    assert!(!line.is_empty());
                    headers.push_str(&line);
                }
                let route = headers.split_whitespace().nth(1).unwrap().to_owned();
                let lower = headers.to_lowercase();
                let length = lower
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map(|length| length.trim().parse::<usize>().unwrap())
                    .unwrap_or_default();
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                if lower.contains("content-encoding: gzip") {
                    let mut decoded = Vec::new();
                    GzDecoder::new(bytes.as_slice())
                        .read_to_end(&mut decoded)
                        .unwrap();
                    bytes = decoded;
                }
                let body: Value = if bytes.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&bytes).unwrap()
                };
                captured.lock().unwrap().push(Request {
                    route: route.clone(),
                    headers,
                    body: body.clone(),
                });
                let response = match route.as_str() {
                    "/v1/sync/diff" => {
                        json!({"workspaceId":"workspace", "snapshotId":"snapshot", "missingBlobs":body["files"].as_array().unwrap().iter().map(|file|file["blobHash"].clone()).collect::<Vec<_>>(), "status":"uploading"})
                    }
                    "/v1/sync/blobs" => {
                        json!({"stored":body["blobs"].as_array().unwrap().len(), "snapshotReady":true,"queuedSemanticJobs":1})
                    }
                    "/v1/sync/mem" => {
                        assert!(
                            body["displayName"]
                                .as_str()
                                .is_some_and(|name| !name.is_empty())
                        );
                        assert!(
                            body["rootPath"]
                                .as_str()
                                .is_some_and(|path| Path::new(path).is_absolute())
                        );
                        json!({"acceptedTurns":body["sessions"].as_array().unwrap().iter().map(|session|session["turns"].as_array().unwrap().len()).sum::<usize>(), "queuedMemJobs":1})
                    }
                    "/v1/retrieve" => {
                        let mut result = json!({"mode":"semantic","freshness":"current","indexingPending":false,"hits":reply_hits.lock().unwrap().clone()});
                        if let Some(timings) = reply_timings.lock().unwrap().as_ref() {
                            result["timingsMs"] = timings.clone();
                        }
                        result
                    }
                    _ => json!({"status":"ready"}),
                };
                let (status, response) =
                    if route.starts_with("/v1/workspaces") && lower.starts_with("get ") {
                        (
                            *reply_list_status.lock().unwrap(),
                            json!({"workspaces":reply_workspaces.lock().unwrap().clone()}),
                        )
                    } else if route.starts_with("/v1/workspaces/")
                        && route.ends_with("/prune")
                        && lower.starts_with("post ")
                    {
                        let key = route.split('/').nth(3).unwrap();
                        let mut rows = reply_workspaces.lock().unwrap();
                        let row = rows
                            .iter_mut()
                            .find(|row| row["workspaceKey"] == key)
                            .unwrap();
                        assert_eq!(row["isWorktree"], true);
                        assert_eq!(body["commonRootHash"], row["commonRootHash"]);
                        assert_eq!(body["pruneRevision"], row["pruneRevision"]);
                        if conflict.swap(false, Ordering::Relaxed) {
                            row["pruneRevision"] = json!("b".repeat(64));
                            (409, json!({"error":{"code":"worktree_changed"}}))
                        } else {
                            rows.retain(|item| item["workspaceKey"] != key);
                            (
                                200,
                                json!({"workspaceKey":key,"deleted":true,"cancelledJobs":0}),
                            )
                        }
                    } else if route.starts_with("/v1/workspaces/") && lower.starts_with("delete ") {
                        let key = route.strip_prefix("/v1/workspaces/").unwrap();
                        reply_workspaces
                            .lock()
                            .unwrap()
                            .retain(|item| item["workspaceKey"] != key);
                        (204, Value::Null)
                    } else if route == "/v1/sync/blobs" {
                        reply_upload
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or((200, response))
                    } else if route == "/v1/retrieve" {
                        reply_retrieve
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or((200, response))
                    } else if route == "/v1/sync/diff" {
                        reply_diff
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or((200, response))
                    } else {
                        (200, response)
                    };
                let body = response.to_string();
                // A best-effort code sync can expire after its request was
                // received. Keep serving the subsequent retrieval.
                let response = format!(
                    "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                if let Err(error) = stream.write_all(response.as_bytes()) {
                    use std::io::ErrorKind;
                    assert!(
                        matches!(route.as_str(), "/v1/sync/diff" | "/v1/sync/blobs")
                            && matches!(
                                error.kind(),
                                ErrorKind::BrokenPipe
                                    | ErrorKind::ConnectionAborted
                                    | ErrorKind::ConnectionReset
                            ),
                        "writing {route} response: {error}"
                    );
                }
            }
        });
        Self {
            url,
            requests,
            hits,
            timings_ms,
            diff_responses,
            retrieve_responses,
            upload_responses,
            workspaces,
            list_status,
            prune_conflict,
            stop,
            job: Some(job),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let result = self.job.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

fn code_hit(path: &str, text: &str) -> Value {
    json!({"kind":"code","path":path,"startLine":2,"endLine":3,"symbol":"answer","blobHash":format!("{:x}",Sha256::digest(text.as_bytes())),"score":1,"reason":"matched"})
}

fn mcp_calls(fixture: &Fixture, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = fixture
        .command()
        .args(["mcp", "--lock-root"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut replies = Vec::new();
    {
        for (index, (name, arguments)) in calls.iter().enumerate() {
            writeln!(stdin, "{}", json!({"jsonrpc":"2.0", "id":index, "method":"tools/call", "params":{"name":name,"arguments":arguments}})).unwrap();
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            replies.push(line);
        }
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let frames = replies
        .iter()
        .map(|line| {
            let frame: Value = serde_json::from_str(line).unwrap();
            assert_ne!(frame["result"]["isError"], true, "{frame}");
            serde_json::from_str(frame["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        })
        .collect::<Vec<Value>>();
    assert_eq!(frames.len(), calls.len());
    frames
}

#[test]
fn cli_no_sync_uses_cached_snapshot_and_keeps_optional_timings() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    fixture.codex("owned", Some(&fixture.root), "needle unsynced turn");
    fixture.run(&["index", "sync", "--code-only"]);
    server.requests.lock().unwrap().clear();
    let timings = json!({"recallMs": 3, "rerankMs": 12, "totalMs": 15});
    *server.timings_ms.lock().unwrap() = Some(timings.clone());
    for args in [
        &["code", "search", "needle", "--no-sync"][..],
        &["mem", "search", "needle", "--semantic", "--no-sync"][..],
    ] {
        let result = fixture.run(args);
        assert_eq!(result["timingsMs"], timings);
        assert!(result.get("stageOutcomes").is_none());
        if args[0] == "code" {
            assert_eq!(result["planCacheHit"], false);
        } else {
            assert!(result.get("planCacheHit").is_none());
        }
    }
    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        for request in requests.iter() {
            assert_eq!(request.route, "/v1/retrieve");
            assert_eq!(request.body["targets"][0]["snapshotId"], "snapshot");
        }
        assert_eq!(requests[0].body["scope"], "code");
        assert_eq!(requests[1].body["scope"], "mem");
    }
    *server.timings_ms.lock().unwrap() = None;
    let result = fixture.run(&["code", "search", "needle", "--no-sync"]);
    assert!(result.get("timingsMs").is_none());
    server.requests.lock().unwrap().clear();
    fixture.run(&["code", "search", "needle"]);
    fixture.run(&["mem", "search", "needle", "--semantic"]);
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|request| request.route == "/v1/sync/diff")
    );
    assert!(
        requests
            .iter()
            .any(|request| request.route == "/v1/sync/mem")
    );
}

#[test]
fn code_search_reports_stage_times_reasons_and_plan_cache_in_cli_and_mcp() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let timings = json!({"planMs":0,"rawRecallMs":6,"recallMs":9,"rerankMs":2,"totalMs":12});
    let stages = json!([
        {"stage":"validation","outcome":"ok","durationMs":1,"reason":null},
        {"stage":"planner","outcome":"ok","durationMs":0,"reason":null},
        {"stage":"recall","outcome":"degraded","durationMs":9,"reason":"database_error"},
        {"stage":"rerank","outcome":"degraded","durationMs":2,"reason":"llm_capacity"}
    ]);
    let response = json!({
        "mode":"semantic","freshness":"indexing","hits":[],"degradedReason":"llm_capacity",
        "timingsMs":timings,"stageOutcomes":stages,"planCacheHit":true
    });
    server.retrieve_responses.lock().unwrap().extend([
        (200, response.clone()),
        (200, response.clone()),
        (200, response),
    ]);
    let args = ["code", "search", "needle", "--deep", "--no-sync"];
    let cli = fixture.run(&args);
    let mcp = mcp_calls(
        &fixture,
        &[(
            "keel_code_search",
            json!({"query":"needle","deep":true,"noSync":true}),
        )],
    );
    for result in [&cli, &mcp[0]] {
        assert_eq!(result["timingsMs"], timings);
        assert_eq!(result["stageOutcomes"], stages);
        assert_eq!(result["degradedReason"], "llm_capacity");
        assert_eq!(result["planCacheHit"], true);
        assert_eq!(result["freshness"], "indexing");
        assert!(result["clientTimingsMs"]["totalMs"].is_u64());
    }
    let human = fixture
        .command_with_json(false)
        .args(args)
        .output()
        .unwrap();
    assert!(human.status.success());
    let text = String::from_utf8(human.stdout).unwrap();
    for expected in [
        "stageOutcomes:",
        "database_error",
        "llm_capacity",
        "planCacheHit: true",
        "rawRecallMs",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for request in requests.iter() {
        assert_eq!(request.route, "/v1/retrieve");
        assert_eq!(request.body["mode"], "deep");
    }
}

#[test]
fn mcp_no_sync_controls_catch_up_and_reports_timings_and_sources() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    fixture.codex("owned", Some(&fixture.root), "needle unsynced turn");
    fixture.run(&["index", "sync", "--code-only"]);
    server.requests.lock().unwrap().clear();
    let timings = json!({"recallMs":1, "rerankMs":0, "totalMs":1});
    *server.timings_ms.lock().unwrap() = Some(timings.clone());
    let replies = mcp_calls(
        &fixture,
        &[
            ("keel_code_search", json!({"query":"needle", "noSync":true})),
            (
                "keel_mem_search",
                json!({"query":"needle", "semantic":true, "noSync":true}),
            ),
            ("keel_code_status", json!({})),
        ],
    );
    for reply in &replies[..2] {
        assert_eq!(reply["timingsMs"], timings);
    }
    assert_eq!(
        replies[2]["configSource"],
        json!({"url":"local", "key":"local"})
    );
    let status = replies[2].to_string();
    assert!(!status.contains("test-key") && !status.contains(&server.url));
    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for request in &requests[..2] {
            assert_eq!(request.route, "/v1/retrieve");
            assert_eq!(request.body["targets"][0]["snapshotId"], "snapshot");
        }
        assert!(
            requests
                .iter()
                .all(|request| !request.route.starts_with("/v1/sync/"))
        );
    }
    server.requests.lock().unwrap().clear();
    mcp_calls(
        &fixture,
        &[
            ("keel_code_search", json!({"query":"needle"})),
            (
                "keel_mem_search",
                json!({"query":"needle", "semantic":true, "noSync":false}),
            ),
        ],
    );
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|request| request.route == "/v1/sync/diff")
    );
    assert!(
        requests
            .iter()
            .any(|request| request.route == "/v1/sync/mem")
    );
}

#[test]
fn unchanged_sync_preserves_json_and_explains_human_summary() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let unchanged = json!({"workspaceId":"workspace", "snapshotId":"same", "missingBlobs":[], "status":"ready", "unchanged":true});
    server
        .diff_responses
        .lock()
        .unwrap()
        .extend([(200, unchanged.clone()), (200, unchanged)]);
    let result = fixture.run(&["index", "sync", "--code-only"]);
    assert_eq!(result["code"]["unchanged"], true);
    let output = fixture
        .command_with_json(false)
        .args(["index", "sync", "--code-only"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Code unchanged; snapshot same"));
    assert!(text.contains("unchanged: true"));
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.route == "/v1/sync/diff")
    );
    assert_eq!(requests[1].body["baseSnapshotId"], "same");
}

#[test]
fn human_search_renders_locations_context_and_stale_warnings() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let old = "first\nfn answer() {\n    42\n}\n";
    fs::write(fixture.root.join("code.rs"), old.replace("42", "43")).unwrap();
    fs::write(fixture.root.join(".keel/rules/safety.md"), "---\nid: safety\nsummary: preserve safety\nseverity: invariant\npaths: ['*.rs']\n---\nSafe code\n").unwrap();
    *server.hits.lock().unwrap() = vec![code_hit("code.rs", old)];
    *server.timings_ms.lock().unwrap() = Some(json!({"recallMs":2,"rerankMs":5,"totalMs":7}));
    let output = fixture
        .command_with_json(false)
        .args(["code", "search", "answer", "--no-sync"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "mode: semantic",
        "freshness: current",
        "timingsMs:",
        "recallMs",
        "rerankMs",
        "totalMs",
        "code.rs:2-3",
        "answer",
        "reason: matched",
        "WARNING: stale",
        "invariants: [\"safety\"]",
        "fn answer() {\n    43",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    *server.timings_ms.lock().unwrap() = None;
    let output = fixture
        .command_with_json(false)
        .args(["code", "search", "answer", "--no-sync"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("timingsMs")
    );
    let output = fixture
        .command_with_json(false)
        .args(["mem", "search", "answer", "--semantic", "--no-sync"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("mode: semantic")
    );
}

#[test]
fn status_reports_field_origins_without_credentials_or_config_paths() {
    let fixture = Fixture::new();
    let server = Server::new();
    let assert_source = |output: Output, url: &str, key: &str| {
        let result = parse(output);
        assert_eq!(result["configSource"], json!({"url":url, "key":key}));
        let text = result.to_string();
        for secret in [
            server.url.as_str(),
            "user-private-key",
            "local-private-key",
            "env-private-key",
            "custom-private-key",
        ] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(!text.contains("context.yaml") && !text.contains("config.local.yaml"));
    };
    assert_source(
        fixture.command().args(["code", "status"]).output().unwrap(),
        "none",
        "none",
    );
    fs::create_dir_all(fixture.home.join(".config/keel")).unwrap();
    fs::write(
        fixture.home.join(".config/keel/context.yaml"),
        format!("context: {{url: '{}', key: user-private-key}}", server.url),
    )
    .unwrap();
    assert_source(
        fixture.command().args(["code", "status"]).output().unwrap(),
        "user",
        "user",
    );
    fs::write(
        fixture.root.join(".keel/config.local.yaml"),
        "context: {key: local-private-key}",
    )
    .unwrap();
    assert_source(
        fixture.command().args(["code", "status"]).output().unwrap(),
        "user",
        "local",
    );
    assert_source(
        fixture
            .command()
            .env("KEEL_CONTEXT_URL", &server.url)
            .args(["code", "status"])
            .output()
            .unwrap(),
        "env",
        "local",
    );
    assert_source(
        fixture
            .command()
            .env("KEEL_CONTEXT_KEY", "env-private-key")
            .args(["code", "status"])
            .output()
            .unwrap(),
        "user",
        "env",
    );
    assert_source(
        fixture
            .command()
            .env("KEEL_CONTEXT_URL", &server.url)
            .env("KEEL_CONTEXT_KEY", "env-private-key")
            .args(["code", "status"])
            .output()
            .unwrap(),
        "env",
        "env",
    );
    fs::write(
        fixture.root.join(".keel/config.local.yaml"),
        "context: {enabled: false}",
    )
    .unwrap();
    let custom = fixture.home.join("custom.yaml");
    fs::write(
        &custom,
        format!(
            "context: {{url: '{}', key: custom-private-key}}",
            server.url
        ),
    )
    .unwrap();
    assert_source(
        fixture
            .command()
            .env("KEEL_CONTEXT_CONFIG", custom)
            .args(["code", "status"])
            .output()
            .unwrap(),
        "user",
        "user",
    );
    assert_source(
        fixture
            .command()
            .env("KEEL_CONTEXT_KEY", "")
            .args(["code", "status"])
            .output()
            .unwrap(),
        "user",
        "env",
    );
}

#[test]
fn retrieve_has_no_path_filter_without_explicit_globs() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["code", "search", "needle"]);
    let requests = server.requests.lock().unwrap();
    let retrieve = requests
        .iter()
        .find(|request| request.route == "/v1/retrieve")
        .unwrap();
    assert!(retrieve.body.get("pathGlobs").is_none_or(Value::is_null));
}

#[test]
fn stale_base_snapshot_retries_once_and_persists_replacement() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fs::write(fixture.root.join("code.rs"), "fn example() {}\n").unwrap();
    fixture.run(&["index", "sync", "--code-only"]);
    server.diff_responses.lock().unwrap().extend([
        (400, json!({"error":"invalid_base_snapshot"})),
        (200, json!({"workspaceId":"workspace","snapshotId":"replacement","missingBlobs":[],"status":"ready"})),
    ]);
    fixture.run(&["index", "sync", "--code-only"]);
    fixture.run(&["index", "sync", "--code-only"]);
    let requests = server.requests.lock().unwrap();
    let diffs = requests
        .iter()
        .filter(|request| request.route == "/v1/sync/diff")
        .collect::<Vec<_>>();
    assert_eq!(diffs.len(), 4);
    assert!(diffs[0].body["baseSnapshotId"].is_null());
    assert_eq!(diffs[1].body["baseSnapshotId"], "snapshot");
    let mut expected_retry = diffs[1].body.clone();
    expected_retry["baseSnapshotId"] = Value::Null;
    assert_eq!(diffs[2].body, expected_retry);
    assert_eq!(diffs[3].body["baseSnapshotId"], "replacement");
    assert!(
        diffs
            .iter()
            .all(|request| request.headers.contains("Authorization: Bearer test-key"))
    );
}

#[test]
fn failed_snapshot_retry_is_bounded_and_clears_persisted_base() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["index", "sync", "--code-only"]);
    server.diff_responses.lock().unwrap().extend([
        (
            400,
            json!({"error":{"code":"invalid_base_snapshot","message":"opaque-private-error"}}),
        ),
        (
            400,
            json!({"error":"invalid_base_snapshot","detail":"opaque-private-error"}),
        ),
    ]);
    let output = fixture
        .command()
        .args(["index", "sync", "--code-only"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("HTTP status 400"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("opaque-private-error"));
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.route == "/v1/sync/diff")
            .count(),
        3
    );
    fixture.run(&["index", "sync", "--code-only"]);
    let requests = server.requests.lock().unwrap();
    let diffs = requests
        .iter()
        .filter(|request| request.route == "/v1/sync/diff")
        .collect::<Vec<_>>();
    assert_eq!(diffs.len(), 4);
    assert!(diffs[2].body["baseSnapshotId"].is_null());
    assert!(diffs[3].body["baseSnapshotId"].is_null());
}

#[test]
fn non_snapshot_failures_do_not_retry_or_clear_the_base() {
    for (status, error) in [
        (400, "invalid_files"),
        (403, "invalid_base_snapshot"),
        (500, "invalid_base_snapshot"),
    ] {
        let fixture = Fixture::new();
        let server = Server::new();
        fixture.configure(&server, "  syncMem: off\n");
        fixture.run(&["index", "sync", "--code-only"]);
        server.diff_responses.lock().unwrap().push_back((
            status,
            json!({"error":error,"detail":"opaque-private-error"}),
        ));
        let output = fixture
            .command()
            .args(["index", "sync", "--code-only"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.contains(&format!("HTTP status {status}")));
        assert!(!diagnostic.contains("opaque-private-error"));
        assert_eq!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|request| request.route == "/v1/sync/diff")
                .count(),
            2
        );
        fixture.run(&["index", "sync", "--code-only"]);
        let requests = server.requests.lock().unwrap();
        let last_diff = requests
            .iter()
            .rev()
            .find(|request| request.route == "/v1/sync/diff")
            .unwrap();
        assert_eq!(last_diff.body["baseSnapshotId"], "snapshot");
    }
}

#[test]
fn invalid_snapshot_without_a_cached_base_is_not_retried() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    server
        .diff_responses
        .lock()
        .unwrap()
        .push_back((400, json!({"error":"invalid_base_snapshot"})));
    let output = fixture
        .command()
        .args(["index", "sync", "--code-only"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].body["baseSnapshotId"].is_null());
}

#[test]
fn memory_only_and_semantic_search_supply_fresh_workspace_metadata() {
    for args in [
        &["index", "sync", "--mem-only"][..],
        &["mem", "search", "needle", "--semantic"][..],
    ] {
        let fixture = Fixture::new();
        let server = Server::new();
        fixture.configure(&server, "");
        fixture.codex("owned", Some(&fixture.root), "needle memory metadata");
        fixture.run(args);
        let canonical = fs::canonicalize(&fixture.root)
            .unwrap()
            .to_string_lossy()
            .trim_start_matches("\\\\?\\")
            .replace('\\', "/");
        let requests = server.requests.lock().unwrap();
        assert!(
            requests.iter().all(
                |request| request.route != "/v1/sync/diff" && request.route != "/v1/sync/blobs"
            )
        );
        let memory = requests
            .iter()
            .filter(|request| request.route == "/v1/sync/mem")
            .collect::<Vec<_>>();
        assert!(!memory.is_empty());
        for request in memory {
            assert_eq!(request.body["displayName"], "repo");
            assert_eq!(request.body["rootPath"], canonical);
            assert_eq!(
                request.body["workspaceKey"],
                format!("{:x}", Sha256::digest(canonical.as_bytes()))
            );
            assert!(request.headers.contains("Content-Encoding: gzip"));
        }
    }
}

#[test]
fn configuration_precedence_and_shared_secret_rejection() {
    let fixture = Fixture::new();
    let server = Server::new();
    fs::create_dir_all(fixture.home.join(".config/keel")).unwrap();
    fs::write(
        fixture.home.join(".config/keel/context.yaml"),
        format!(
            "context: {{url: '{}', key: user-key, watch: false}}",
            server.url
        ),
    )
    .unwrap();
    fixture.run(&["code", "status"]);
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .headers
            .contains("Bearer user-key")
    );
    fixture.configure(&server, "");
    fixture.run(&["code", "status"]);
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .headers
            .contains("Bearer test-key")
    );
    parse(
        fixture
            .command()
            .env("KEEL_CONTEXT_KEY", "env-key")
            .args(["code", "status"])
            .output()
            .unwrap(),
    );
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .headers
            .contains("Bearer env-key")
    );
    for field in ["key", "url"] {
        fs::write(
            fixture.root.join(".keel/config.yaml"),
            format!("context: {{{field}: forbidden-secret}}\n"),
        )
        .unwrap();
        let output = fixture.command().args(["code", "status"]).output().unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&format!("context.{field} is forbidden")),
            "{error}"
        );
        assert!(!error.contains("forbidden-secret"));
        assert!(
            !fixture
                .command()
                .arg("doctor")
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn custom_user_config_and_windows_appdata_precedence() {
    let fixture = Fixture::new();
    let server = Server::new();
    fs::create_dir_all(fixture.home.join(".config/keel")).unwrap();
    fs::create_dir_all(fixture.home.join("appdata/keel")).unwrap();
    fs::write(
        fixture.home.join(".config/keel/context.yaml"),
        format!("context: {{url: '{}', key: home-key}}", server.url),
    )
    .unwrap();
    fs::write(
        fixture.home.join("appdata/keel/context.yaml"),
        "context: {key: appdata-key}",
    )
    .unwrap();
    fixture.run(&["code", "status"]);
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .headers
            .contains(if cfg!(windows) {
                "Bearer appdata-key"
            } else {
                "Bearer home-key"
            })
    );
    let custom = fixture.home.join("custom.yaml");
    fs::write(
        &custom,
        format!("context: {{url: '{}', key: custom-key}}", server.url),
    )
    .unwrap();
    parse(
        fixture
            .command()
            .env("KEEL_CONTEXT_CONFIG", &custom)
            .args(["code", "status"])
            .output()
            .unwrap(),
    );
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .headers
            .contains("Bearer custom-key")
    );
    let output = fixture
        .command()
        .current_dir(fixture.home.join(".config/keel"))
        .args(["code", "status"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    fs::create_dir(fixture.home.join(".config/keel/.git")).unwrap();
    assert!(
        !fixture
            .command()
            .current_dir(fixture.home.join(".config/keel"))
            .args(["code", "status"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn sync_gzip_hashes_ignores_and_project_redaction_are_incremental() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    fs::write(fixture.root.join("good.rs"), "fn good() {}\n").unwrap();
    fs::write(fixture.root.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(fixture.root.join(".keelignore"), "private.txt\n").unwrap();
    for name in ["ignored.txt", "private.txt", ".env", "policy.txt"] {
        fs::write(fixture.root.join(name), b"secret text").unwrap();
    }
    fs::write(fixture.root.join("binary.bin"), b"binary\0").unwrap();
    fs::write(
        fixture.root.join(".keel/config.yaml"),
        "version: 1\ncontext: {ignore: ['policy.txt']}",
    )
    .unwrap();
    fixture.codex("owned", Some(&fixture.root), "needle sk-secret123456 ghp_123456789012 ghu_123456789012 AKIA1234567890123456 Bearer top.secret\n-----BEGIN PRIVATE KEY-----\nprivate\n-----END PRIVATE KEY-----");
    fixture.codex(
        "foreign",
        Some(fixture.temp.path()),
        "FOREIGN PRIVATE SESSION",
    );
    fixture.codex("unknown", None, "UNATTRIBUTED PRIVATE SESSION");
    fixture.run(&["index", "sync"]);
    {
        let requests = server.requests.lock().unwrap();
        assert!(requests.iter().all(|request| {
            request.headers.contains("Authorization: Bearer test-key")
                && !request.headers.to_lowercase().contains("device")
        }));
        let manifest = &requests
            .iter()
            .find(|request| request.route == "/v1/sync/diff")
            .unwrap()
            .body;
        assert_eq!(manifest["workspaceKey"].as_str().unwrap().len(), 64);
        assert!(!manifest.to_string().contains("config.local"));
        let indexed = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect::<Vec<_>>();
        for name in [
            "ignored.txt",
            "private.txt",
            ".env",
            "binary.bin",
            "policy.txt",
        ] {
            assert!(!indexed.contains(&name), "{indexed:?}");
        }
        let blobs = requests
            .iter()
            .find(|request| request.route == "/v1/sync/blobs")
            .unwrap();
        assert!(blobs.headers.contains("Content-Encoding: gzip"));
        for blob in blobs.body["blobs"].as_array().unwrap() {
            let bytes = STANDARD
                .decode(blob["contentBase64"].as_str().unwrap())
                .unwrap();
            assert_eq!(blob["blobHash"], format!("{:x}", Sha256::digest(&bytes)));
        }
        let memory = requests
            .iter()
            .find(|request| request.route == "/v1/sync/mem")
            .unwrap();
        assert!(memory.headers.contains("Content-Encoding: gzip"));
        let text = memory.body.to_string();
        assert!(text.contains("[REDACTED]"));
        for secret in [
            "sk-secret",
            "ghp_",
            "ghu_",
            "AKIA",
            "top.secret",
            "BEGIN PRIVATE",
            "FOREIGN PRIVATE",
            "UNATTRIBUTED PRIVATE",
        ] {
            assert!(!text.contains(secret), "{secret}");
        }
    }
    let count = server
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.route == "/v1/sync/mem")
        .count();
    fixture.run(&["index", "sync", "--mem-only"]);
    assert_eq!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.route == "/v1/sync/mem")
            .count(),
        count
    );
    let path = fixture.home.join(".codex/sessions/owned.jsonl");
    writeln!(fs::OpenOptions::new().append(true).open(path).unwrap(), "{}", json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"second turn"}]}})).unwrap();
    fixture.run(&["index", "sync", "--mem-only"]);
    let requests = server.requests.lock().unwrap();
    let last = requests.last().unwrap();
    assert_eq!(last.route, "/v1/sync/mem");
    assert_eq!(last.body["sessions"][0]["fromTurn"], 2);
    assert_eq!(
        last.body["sessions"][0]["turns"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn sync_mem_off_and_keel_only_never_upload_transcripts() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.codex("owned", Some(&fixture.root), "TRANSCRIPT PRIVATE");
    fs::write(
        fixture.root.join(".keel/tasks/note.md"),
        "artifact needle sk-private123456",
    )
    .unwrap();
    fixture.configure(&server, "  syncMem: off\n");
    fixture.run(&["index", "sync", "--mem-only"]);
    assert!(server.requests.lock().unwrap().is_empty());
    fixture.configure(&server, "  syncMem: keel_only\n");
    fixture.run(&["index", "sync", "--mem-only"]);
    let requests = server.requests.lock().unwrap();
    let sessions = requests[0].body["sessions"].as_array().unwrap();
    assert!(sessions.iter().all(|session| session["source"] == "keel"));
    assert!(!requests[0].body.to_string().contains("TRANSCRIPT PRIVATE"));
}

#[test]
fn interrupted_upload_resumes_only_for_an_identical_manifest() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let path = fixture.root.join("live.rs");
    fs::write(&path, "fn edited_now() {}\n").unwrap();
    let fail_once = || {
        server
            .upload_responses
            .lock()
            .unwrap()
            .push_back((503, json!({})))
    };
    fail_once();
    let result = fixture.run(&["code", "search", "edited_now"]);
    assert_eq!(result["hits"][0]["source"], "local");
    assert!(!result["warnings"].as_array().unwrap().is_empty());
    server.requests.lock().unwrap().clear();
    fixture.run(&["index", "sync", "--code-only"]);
    assert_eq!(server.requests.lock().unwrap()[0].route, "/v1/sync/blobs");
    fs::write(&path, "fn replaced() {}\n").unwrap();
    fail_once();
    assert!(
        !fixture
            .command()
            .args(["index", "sync", "--code-only"])
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(&path, "fn newest() {}\n").unwrap();
    server.requests.lock().unwrap().clear();
    fixture.run(&["index", "sync", "--code-only"]);
    assert_eq!(server.requests.lock().unwrap()[0].route, "/v1/sync/diff");
}

#[test]
fn indexing_search_overlays_moved_new_and_deleted_files_without_sync() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n  ignore: ['ignored.rs']\n");
    let old = "first\nfn answer() {\n  42\n}\n";
    for name in ["changed.rs", "removed.rs"] {
        fs::write(fixture.root.join(name), old).unwrap();
    }
    fixture.run(&["index", "sync", "--code-only"]);
    server.requests.lock().unwrap().clear();
    fs::rename(
        fixture.root.join("removed.rs"),
        fixture.root.join("renamed.rs"),
    )
    .unwrap();
    fs::write(
        fixture.root.join("changed.rs"),
        "first\n\n\n\nfn answer() {\n  43\n}\n",
    )
    .unwrap();
    for path in ["new.rs", "ignored.rs", "hidden.key", ".env", "filtered.txt"] {
        fs::write(fixture.root.join(path), "fn answer() {}\n").unwrap();
    }
    let response = json!({"mode":"lexical","freshness":"indexing","indexingPending":13,"availability":"ready",
        "searchable":true,"semanticCoverage":0.25,"jobs":{"pending":13},"hits":[code_hit("changed.rs",old),code_hit("removed.rs",old),code_hit("ignored.rs",old)]});
    server
        .retrieve_responses
        .lock()
        .unwrap()
        .extend([(200, response.clone()), (200, response)]);
    let cli = fixture.run(&["code", "search", "answer", "--no-sync", "--path", "*.rs"]);
    let mcp = mcp_calls(
        &fixture,
        &[(
            "keel_code_search",
            json!({"query":"answer","paths":["*.rs"],"noSync":true}),
        )],
    );
    for result in [&cli, &mcp[0]] {
        assert_eq!(result["freshness"], "indexing");
        assert_eq!(result["semanticCoverage"], 0.25);
        assert_eq!(result["searchable"], true);
        let hits = result["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 3, "{result}");
        for name in ["new.rs", "renamed.rs", "changed.rs"] {
            let hit = hits.iter().find(|hit| hit["path"] == name).unwrap();
            assert_eq!(hit["source"], "local");
            assert!(hit["text"].as_str().unwrap().contains("fn answer()"));
            if name == "changed.rs" {
                assert_eq!(hit["startLine"], 5);
                assert!(hit["text"].as_str().unwrap().contains("43"));
            }
        }
    }
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.route == "/v1/retrieve")
    );
}

#[test]
fn live_search_handles_missing_expired_and_offline_but_never_masks_denials() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fs::write(fixture.root.join("file.rs"), "fn current_symbol() {}\n").unwrap();
    let args = ["code", "search", "current_symbol", "--no-sync"];
    server.retrieve_responses.lock().unwrap().push_back((
        200,
        json!({"availability":"no_snapshot","searchable":false,"hits":[]}),
    ));
    let cold = fixture.run(&args);
    assert_eq!(cold["hits"][0]["path"], "file.rs");
    assert_eq!(cold["availability"], "partial");
    fixture.run(&["index", "sync", "--code-only"]);
    server.retrieve_responses.lock().unwrap().extend([
        (400, json!({"error":{"code":"invalid_snapshot"}})),
        (200, json!({"mode":"lexical","hits":[]})),
        (503, json!({"error":"temporary"})),
        (403, json!({"error":"workspace_forbidden"})),
    ]);
    let rebased = fixture.run(&args);
    assert_eq!(rebased["snapshotRebased"], true);
    assert_eq!(rebased["hits"][0]["source"], "local");
    let fallback = fixture.run(&args);
    assert_eq!(fallback["hits"][0]["path"], "file.rs");
    assert_eq!(fallback["mode"], "local");
    assert_eq!(fallback["degradedReason"], "remote_unavailable");
    let denied = fixture.command().args(args).output().unwrap();
    assert!(!denied.status.success());
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("current_symbol"));
    drop(server);
    let offline = fixture.run(&args);
    assert_eq!(offline["mode"], "local");
    assert_eq!(offline["hits"][0]["path"], "file.rs");
}

#[test]
fn local_fallback_distinguishes_search_and_database_failures_without_echoing_errors() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    fs::write(fixture.root.join("file.rs"), "fn current_symbol() {}\n").unwrap();
    for (status, code) in [
        (504, "search_timeout"),
        (504, "database_timeout"),
        (500, "database_error"),
    ] {
        server.retrieve_responses.lock().unwrap().push_back((
            status,
            json!({"error":{"code":code,"message":"private detail"}}),
        ));
        let result = fixture.run(&["code", "search", "current_symbol", "--no-sync"]);
        assert_eq!(result["mode"], "local");
        assert_eq!(result["degradedReason"], code);
        assert_eq!(result["planCacheHit"], false);
        assert_eq!(result["hits"][0]["path"], "file.rs");
        assert!(!result.to_string().contains("private detail"));
    }
}

#[test]
fn hydration_staleness_invariants_budget_and_traversal() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let text = "first\nfn answer() {\n    42\n}\n";
    fs::write(fixture.root.join("code.rs"), text).unwrap();
    fs::write(fixture.root.join(".keel/rules/safety.md"), "---\nid: safety\nsummary: preserve safety\nseverity: invariant\npaths: ['*.rs']\n---\nSafe code\n").unwrap();
    *server.hits.lock().unwrap() = vec![
        code_hit("code.rs", text),
        code_hit("../outside.rs", text),
        code_hit("C:/outside.rs", text),
    ];
    let result = fixture.run(&["code", "search", "answer", "--max-chars", "12000"]);
    assert_eq!(result["hits"].as_array().unwrap().len(), 1);
    assert_eq!(result["hits"][0]["text"], "fn answer() {\n    42");
    assert_eq!(result["hits"][0]["stale"], false);
    assert_eq!(result["hits"][0]["invariants"], json!(["safety"]));
    fs::write(
        fixture.root.join("code.rs"),
        text.replace("42", &"43".repeat(1000)),
    )
    .unwrap();
    let result = fixture.run(&[
        "code",
        "search",
        "answer",
        "--max-chars",
        "1400",
        "--path",
        "*.rs",
        "--lexical",
    ]);
    assert_eq!(result["hits"][0]["stale"], true);
    assert!(serde_json::to_string(&result).unwrap().chars().count() <= 1400);
    assert_eq!(result["truncated"], true);
    assert!(
        !fixture
            .command()
            .args(["code", "search", "answer", "--max-chars", "5"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let requests = server.requests.lock().unwrap();
    let request = requests
        .iter()
        .rev()
        .find(|request| request.route == "/v1/retrieve" && request.body["mode"] == "lexical")
        .unwrap();
    assert_eq!(request.body["mode"], "lexical");
    assert_eq!(request.body["pathGlobs"], json!(["*.rs"]));
}

#[test]
fn linked_hydration_uses_workspace_key_not_identical_paths() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "  syncMem: off\n");
    let other = fixture.temp.path().join("other");
    fs::create_dir_all(other.join(".keel")).unwrap();
    fs::write(other.join(".keel/config.yaml"), "version: 1\n").unwrap();
    fs::copy(
        fixture.root.join(".keel/config.local.yaml"),
        other.join(".keel/config.local.yaml"),
    )
    .unwrap();
    fs::write(
        fixture.root.join(".keel/config.yaml"),
        "version: 1\nrepos:\n  - {name: other, path: ../other}\n",
    )
    .unwrap();
    let mut hits = Vec::new();
    for (root, text) in [
        (&fixture.root, "first\nprimary\nend\n"),
        (&other, "first\nsecondary\nend\n"),
    ] {
        fs::write(root.join("code.rs"), text).unwrap();
        let canonical = fs::canonicalize(root)
            .unwrap()
            .to_string_lossy()
            .trim_start_matches("\\\\?\\")
            .replace('\\', "/");
        let mut hit = code_hit("code.rs", text);
        hit["workspaceKey"] = json!(format!("{:x}", Sha256::digest(canonical.as_bytes())));
        hits.push(hit);
    }
    *server.hits.lock().unwrap() = hits;
    let result = fixture.run(&["code", "search", "answer", "--linked"]);
    assert_eq!(result["hits"].as_array().unwrap().len(), 2);
    assert_eq!(result["hits"][0]["text"], "primary\nend");
    assert_eq!(result["hits"][1]["text"], "secondary\nend");
    assert_eq!(
        server.requests.lock().unwrap().last().unwrap().body["targets"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn semantic_memory_hydrates_and_offline_search_falls_back() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    fixture.codex(
        "owned",
        Some(&fixture.root),
        "semantic needle historical decision",
    );
    let sessions = fixture.run(&["mem", "sessions", "--scope", "project"]);
    let session = &sessions["items"][0];
    *server.hits.lock().unwrap() = vec![
        json!({"kind":"mem","source":"codex","sessionKey":session["id"],"turn":1,"score":1,"reason":"intent"}),
    ];
    let result = fixture.run(&["mem", "search", "needle", "--semantic"]);
    assert_eq!(result["mode"], "semantic");
    assert!(
        result["hits"][0]["text"]
            .as_str()
            .unwrap()
            .contains("historical decision")
    );
    assert_eq!(
        server.requests.lock().unwrap().last().unwrap().body["scope"],
        "mem"
    );
    let output = fixture
        .command()
        .env("KEEL_CONTEXT_URL", "http://127.0.0.1:1")
        .args(["mem", "search", "needle", "--semantic"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("local streaming search"));
    assert!(!parse(output)["items"].as_array().unwrap().is_empty());
    assert!(
        !fixture.run(&["mem", "search", "needle"])["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn mcp_remote_tools_semantic_and_locked_root() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    let text = "one\ntwo\nthree\n";
    fs::write(fixture.root.join("code.rs"), text).unwrap();
    *server.hits.lock().unwrap() = vec![code_hit("code.rs", text)];
    let mut child = fixture
        .command()
        .args(["mcp", "--lock-root"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut replies = Vec::new();
    {
        for (id, name, args) in [
            (1, "keel_code_search", json!({"query":"two"})),
            (2, "keel_code_status", json!({})),
            (3, "keel_mem_search", json!({"query":"two","semantic":true})),
            (4, "keel_code_status", json!({"root":fixture.home})),
            (
                5,
                "keel_code_search",
                json!({"query":"two","repos":[fixture.home]}),
            ),
        ] {
            writeln!(stdin,"{}",json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            replies.push(line);
        }
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let frames: Vec<Value> = replies
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 5);
    for frame in &frames[..3] {
        assert_ne!(frame["result"]["isError"], true, "{frame}");
    }
    for frame in &frames[3..] {
        assert_eq!(frame["result"]["isError"], true, "{frame}");
    }
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.route == "/v1/retrieve" && request.body["scope"] == "mem")
    );
}

#[test]
fn secret_config_symlinks_are_rejected() {
    let fixture = Fixture::new();
    let server = Server::new();
    let source = fixture.home.join("secret.yaml");
    fs::write(
        &source,
        format!("context: {{url: '{}', key: private-key}}", server.url),
    )
    .unwrap();
    let target = fixture.root.join(".keel/config.local.yaml");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&source, &target).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(&source, &target).is_err() {
        return;
    }
    let output = fixture.command().args(["code", "status"]).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("symbolic links"));
    assert!(server.requests.lock().unwrap().is_empty());
}

#[test]
fn linked_directories_cannot_supply_config_or_hydrated_code() {
    let fixture = Fixture::new();
    let server = Server::new();
    let outside = fixture.temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(
        outside.join("context.yaml"),
        format!("context: {{url: '{}', key: private-key}}", server.url),
    )
    .unwrap();
    fs::write(outside.join("secret.rs"), "one\ntwo\nthree\n").unwrap();
    let link = fixture.root.join("linked");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success()
    );
    let output = fixture
        .command()
        .env("KEEL_CONTEXT_CONFIG", link.join("context.yaml"))
        .args(["code", "status"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(server.requests.lock().unwrap().is_empty());
    fixture.configure(&server, "  syncMem: off\n");
    *server.hits.lock().unwrap() = vec![code_hit("linked/secret.rs", "one\ntwo\nthree\n")];
    let result = fixture.run(&["code", "search", "secret"]);
    assert!(result["hits"].as_array().unwrap().is_empty());
    assert!(!result["warnings"].as_array().unwrap().is_empty());
}

#[test]
fn project_sync_includes_text_artifacts_but_never_secret_configuration() {
    let fixture = Fixture::new();
    let server = Server::new();
    fixture.configure(&server, "");
    fs::write(
        fixture.root.join(".keel/notes.json"),
        r#"{"note":"artifact sk-private123456"}"#,
    )
    .unwrap();
    fs::write(
        fixture.root.join(".keel/tasks/meta.json"),
        r#"{"title":"task metadata"}"#,
    )
    .unwrap();
    let custom = fixture.root.join("user-defaults.yaml");
    fs::write(
        &custom,
        format!(
            "context: {{url: '{}', key: opaque-private-secret}}",
            server.url
        ),
    )
    .unwrap();
    parse(
        fixture
            .command()
            .env("KEEL_CONTEXT_CONFIG", &custom)
            .args(["index", "sync"])
            .output()
            .unwrap(),
    );
    let requests = server.requests.lock().unwrap();
    let manifest = requests
        .iter()
        .find(|request| request.route == "/v1/sync/diff")
        .unwrap();
    assert!(!manifest.body.to_string().contains("user-defaults.yaml"));
    let memory = requests
        .iter()
        .filter(|request| request.route == "/v1/sync/mem")
        .map(|request| request.body.to_string())
        .collect::<String>();
    assert!(memory.contains("artifact [REDACTED]"));
    assert!(memory.contains("task metadata"));
    assert!(!memory.contains("test-key"));
    assert!(!memory.contains("opaque-private-secret"));
}

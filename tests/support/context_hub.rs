use super::WAIT;
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_keel");

struct Request {
    route: String,
    body: Value,
    release: mpsc::Sender<()>,
}
struct Http {
    url: String,
    requests: mpsc::Receiver<Request>,
    stopped: Arc<AtomicBool>,
    job: Option<thread::JoinHandle<()>>,
}

impl Http {
    fn new(hold: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sent, requests) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let job = thread::spawn(move || {
            let mut jobs = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                let sent = sent.clone();
                let stop = stop.clone();
                jobs.push(thread::spawn(move || {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut headers = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap() == 0 { return; }
                        if line == "\r\n" { break; }
                        headers.push_str(&line);
                    }
                    let route = headers.split_whitespace().nth(1).unwrap().to_owned();
                    let lower = headers.to_ascii_lowercase();
                    let length = lower.lines().find_map(|line| line.strip_prefix("content-length: ")).map(|length| length.trim().parse::<usize>().unwrap()).unwrap_or(0);
                    let mut bytes = vec![0; length];
                    reader.read_exact(&mut bytes).unwrap();
                    if lower.contains("content-encoding: gzip") {
                        let mut raw = Vec::new();
                        GzDecoder::new(bytes.as_slice()).read_to_end(&mut raw).unwrap(); bytes = raw;
                    }
                    let body: Value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
                    let (release, released) = mpsc::channel();
                    sent.send(Request { route: route.clone(), body: body.clone(), release }).unwrap();
                    if route.starts_with(hold) && !hold.is_empty() {
                        while !stop.load(Ordering::Relaxed) {
                            match released.recv_timeout(Duration::from_millis(10)) {
                                Ok(()) => break,
                                Err(mpsc::RecvTimeoutError::Timeout) => (),
                                Err(_) => break,
                            }
                        }
                    }
                    let response = match route.as_str() {
                        "/v1/sync/diff" => json!({"workspaceId":"workspace", "snapshotId":"snapshot", "missingBlobs":[], "status":"ready"}),
                        "/v1/sync/mem" => json!({"acceptedTurns":body["sessions"].as_array().unwrap().iter().map(|session|session["turns"].as_array().unwrap().len()).sum::<usize>(),"queuedMemJobs":0}),
                        "/v1/retrieve" => json!({"mode":"lexical","freshness":"current","indexingPending":false,"hits":[]}),
                        _ => json!({"status":"ready"}),
                    }.to_string();
                    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response);
                }));
            }
            for job in jobs {
                job.join().unwrap();
            }
        });
        Self {
            url,
            requests,
            stopped,
            job: Some(job),
        }
    }

    fn next(&self) -> Request {
        self.requests
            .recv_timeout(WAIT)
            .expect("missing HTTP request")
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.job.take().unwrap().join();
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    home: PathBuf,
    cwd: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let cwd = temp.path().join("unmarked-hub");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&cwd).unwrap();
        Self { temp, home, cwd }
    }
    fn repo(&self, name: &str, http: &Http, watch: bool) -> PathBuf {
        self.repo_with_timeout(name, http, watch, 30_000)
    }
    fn repo_with_timeout(&self, name: &str, http: &Http, watch: bool, timeout_ms: u64) -> PathBuf {
        let root = self.temp.path().join(name);
        fs::create_dir_all(root.join(".keel/rules")).unwrap();
        fs::write(root.join(".keel/config.yaml"), "version: 1\n").unwrap();
        fs::write(root.join(".keel/config.local.yaml"), format!("context: {{url: '{}', key: test-key, watch: {watch}, syncMem: off, timeoutMs: {timeout_ms}}}\n", http.url)).unwrap();
        fs::write(root.join("file.rs"), "initial\n").unwrap();
        root
    }
    fn hub(&self, locked: Option<&Path>) -> Hub {
        let mut command = Command::new(BIN);
        command.current_dir(&self.cwd).arg("mcp");
        if let Some(root) = locked {
            command.arg("--root").arg(root).arg("--lock-root");
        }
        command
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("appdata"))
            .env("LOCALAPPDATA", self.home.join("cache"))
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env("KEEL_CEILING_DIRS", self.temp.path());
        for name in [
            "KEEL_CONTEXT_URL",
            "KEEL_CONTEXT_KEY",
            "KEEL_CONTEXT_CONFIG",
            "KEEL_MEM_DIRS",
        ] {
            command.env_remove(name);
        }
        Hub::launch(command)
    }
}

impl Hub {
    pub(super) fn launch(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = child.stdout.take().unwrap();
        let (sent, received) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if sent
                    .send(serde_json::from_str::<Value>(&line).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        Hub {
            child,
            input,
            received,
            reader: Some(reader),
        }
    }
}

pub(super) struct Hub {
    child: Child,
    input: Option<ChildStdin>,
    received: mpsc::Receiver<Value>,
    reader: Option<thread::JoinHandle<()>>,
}
impl Hub {
    pub(super) fn send(&mut self, value: Value) {
        writeln!(self.input.as_mut().unwrap(), "{value}").unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
    }
    fn call(&mut self, id: u64, name: &str, args: Value) {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}));
    }
    pub(super) fn response(&self) -> Value {
        self.received
            .recv_timeout(WAIT)
            .expect("MCP response blocked")
    }
    fn check_reused_ids(&mut self, http: &Http, root: &Path) {
        // Occupying all four remote slots proves the cancelled jobs have
        // been reaped before EOF, which would itself suppress late replies.
        for id in 1..=4 {
            self.call(id, "keel_code_status", json!({"root":root}));
        }
        let held = [http.next(), http.next(), http.next(), http.next()];
        for request in held {
            assert!(request.route.starts_with("/v1/status"), "{}", request.route);
            request.release.send(()).unwrap();
        }
        let mut ids = Vec::new();
        for _ in 0..4 {
            let reply = self.response();
            assert_eq!(success(&reply)["status"], "ready");
            ids.push(reply["id"].as_u64().unwrap());
        }
        ids.sort();
        assert_eq!(ids, [1, 2, 3, 4]);
    }
    pub(super) fn finish(&mut self) {
        self.input.take();
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                break;
            }
            assert!(Instant::now() < deadline, "MCP shutdown timed out");
            thread::sleep(Duration::from_millis(10));
        }
        self.reader.take().unwrap().join().unwrap();
        assert!(self.received.try_recv().is_err(), "unexpected MCP response");
    }
}
impl Drop for Hub {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
fn success(response: &Value) -> Value {
    assert_ne!(response["result"]["isError"], true, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn held_remote_search_does_not_block_ping_rules_or_local_memory() {
    let http = Http::new("/v1/retrieve");
    let fixture = Fixture::new();
    let root = fixture.repo("repo", &http, false);
    let mut hub = fixture.hub(None);
    hub.call(
        1,
        "keel_code_search",
        json!({"root":root,"query":"hold","noSync":true}),
    );
    let held = http.next();
    assert_eq!(held.route, "/v1/retrieve");
    hub.send(json!({"jsonrpc":"2.0","id":2,"method":"ping"}));
    hub.call(3, "keel_rules_list", json!({"root":root}));
    hub.call(
        4,
        "keel_mem_search",
        json!({"root":root,"query":"local","source":"keel"}),
    );
    for expected in [2, 3, 4] {
        assert_eq!(hub.response()["id"], expected);
    }
    hub.call(
        5,
        "keel_context",
        json!({"root":root,"sessionLimit":0,"hotspotLimit":0}),
    );
    let context = hub.response();
    assert_eq!(context["id"], 5);
    success(&context);
    hub.call(6, "keel_task_list", json!({"root":root}));
    let tasks = hub.response();
    assert_eq!(tasks["id"], 6);
    success(&tasks);
    held.release.send(()).unwrap();
    let response = hub.response();
    assert_eq!(response["id"], 1);
    success(&response);
    hub.finish();
}

#[test]
fn delayed_code_search_outlasts_old_deadline_but_respects_shorter_configuration() {
    let http = Http::new("/v1/retrieve");
    let fixture = Fixture::new();
    let defaults = fixture.repo("defaults", &http, false);
    fs::write(
        defaults.join(".keel/config.local.yaml"),
        format!(
            "context: {{url: '{}', key: test-key, watch: false, syncMem: off}}\n",
            http.url
        ),
    )
    .unwrap();
    let capped = fixture.repo_with_timeout("capped", &http, false, 2_600);
    let mut hub = fixture.hub(None);
    let mut held = Vec::new();
    for (id, root, mode) in [
        (1, &defaults, "auto"),
        (2, &defaults, "lexical"),
        (3, &capped, "deep"),
    ] {
        hub.call(
            id,
            "keel_code_search",
            json!({"root":root,"query":"needle","noSync":true,
                   "lexical":mode == "lexical","deep":mode == "deep"}),
        );
        let request = http.next();
        assert_eq!(request.route, "/v1/retrieve");
        assert_eq!(request.body["mode"], mode);
        held.push(request.release);
    }
    // The last request must fall back while the two older requests are
    // still in flight. Its configured deadline is the release signal.
    let expired = hub.response();
    assert_eq!(expired["id"], 3);
    assert_eq!(success(&expired)["mode"], "local");
    for release in held {
        release.send(()).unwrap();
    }
    let mut replies = [hub.response(), hub.response()];
    replies.sort_by_key(|reply| reply["id"].as_u64().unwrap());
    for (expected, reply) in [1, 2].into_iter().zip(replies) {
        assert_eq!(reply["id"], expected);
        assert_eq!(success(&reply)["freshness"], "current");
    }
    assert!(http.requests.try_recv().is_err());
    hub.finish();
}

#[test]
fn different_repositories_sync_concurrently_but_same_root_skips() {
    let http = Http::new("/v1/sync/diff");
    let fixture = Fixture::new();
    let first = fixture.repo("first", &http, true);
    let second = fixture.repo("second", &http, true);
    let mut hub = fixture.hub(None);
    // Watchers take the same per-root sync lock without a foreground
    // search's 400ms catch-up deadline. Hold both real code diffs until
    // searches through nested paths have observed both locks.
    for (id, root) in [(1, &first), (2, &second)] {
        hub.call(id, "keel_rules_list", json!({"root":root}));
        let reply = hub.response();
        assert_eq!(reply["id"], id);
        success(&reply);
    }
    let held_first = http.next();
    assert_eq!(held_first.route, "/v1/sync/diff");
    let held_second = http.next();
    assert_eq!(held_second.route, "/v1/sync/diff");
    assert_ne!(
        held_first.body["workspaceKey"],
        held_second.body["workspaceKey"]
    );
    for (id, root) in [(3, &first), (4, &second)] {
        hub.call(
            id,
            "keel_code_search",
            json!({"root":root.join(".keel"),"query":"same"}),
        );
        let same = hub.response();
        assert_eq!(same["id"], id);
        assert!(
            success(&same)["warnings"]
                .to_string()
                .contains("sync already in progress")
        );
        assert_eq!(http.next().route, "/v1/retrieve");
    }
    held_first.release.send(()).unwrap();
    held_second.release.send(()).unwrap();
    // Both syncs must complete and make their snapshots visible to search.
    for (id, root) in [(5, &first), (6, &second)] {
        let deadline = Instant::now() + WAIT;
        loop {
            hub.call(
                id,
                "keel_code_search",
                json!({"root":root,"query":"synced","noSync":true}),
            );
            let reply = hub.response();
            assert_eq!(reply["id"], id);
            assert!(success(&reply)["warnings"].as_array().unwrap().is_empty());
            let retrieve = http.next();
            assert_eq!(retrieve.route, "/v1/retrieve");
            if retrieve.body["targets"][0]["snapshotId"] == "snapshot" {
                break;
            }
            assert!(Instant::now() < deadline, "missing snapshot for {root:?}");
        }
    }
    hub.finish();
}

#[test]
fn remote_pool_limits_inflight_jobs_and_cancels_queued_work() {
    let http = Http::new("/v1/");
    let fixture = Fixture::new();
    let root = fixture.repo("repo", &http, false);
    let mut hub = fixture.hub(None);
    for (id, name, semantic) in [
        (1, "keel_code_search", false),
        (2, "keel_code_status", false),
        (3, "keel_mem_search", true),
        (4, "keel_code_search", false),
    ] {
        let args = if name == "keel_code_status" {
            json!({"root":root})
        } else if semantic {
            json!({"root":root,"query":"held","semantic":true,"noSync":true})
        } else {
            json!({"root":root,"query":"held","noSync":true})
        };
        hub.call(id, name, args);
    }
    let held = [http.next(), http.next(), http.next(), http.next()];
    hub.call(
        5,
        "keel_code_search",
        json!({"root":root,"query":"cancel queued","noSync":true}),
    );
    hub.call(
        6,
        "keel_code_search",
        json!({"root":root,"query":"queued","noSync":true}),
    );
    hub.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":5}}));
    hub.send(json!({"jsonrpc":"2.0","id":9,"method":"ping"}));
    assert_eq!(hub.response()["id"], 9);
    assert!(
        http.requests
            .recv_timeout(Duration::from_millis(150))
            .is_err()
    );
    for request in held {
        request.release.send(()).unwrap();
    }
    let queued = http.next();
    assert_eq!(queued.body["query"], "queued");
    queued.release.send(()).unwrap();
    let mut ids = Vec::new();
    for _ in 0..5 {
        let response = hub.response();
        success(&response);
        ids.push(response["id"].as_u64().unwrap());
    }
    ids.sort();
    assert_eq!(ids, vec![1, 2, 3, 4, 6]);
    hub.finish();
}

#[test]
fn cancellation_stops_sync_followups_and_does_not_poison_reused_id() {
    let http = Http::new("/v1/");
    let fixture = Fixture::new();
    let root = fixture.repo("repo", &http, false);
    // Memory and code searches share sync_until and the cancellation flag.
    // Hold a real memory sync so the 400ms code catch-up budget cannot
    // advance to retrieval before the test has sent the cancellation.
    let config = root.join(".keel/config.local.yaml");
    fs::write(
        &config,
        fs::read_to_string(&config)
            .unwrap()
            .replace("syncMem: off", "syncMem: keel_only"),
    )
    .unwrap();
    fs::create_dir(root.join(".keel/tasks")).unwrap();
    fs::write(root.join(".keel/tasks/note.md"), "pending memory").unwrap();
    let mut hub = fixture.hub(None);
    hub.call(
        1,
        "keel_mem_search",
        json!({"root":root,"query":"cancel","semantic":true}),
    );
    let sync = http.next();
    assert_eq!(sync.route, "/v1/sync/mem");
    hub.call(
        3,
        "keel_code_search",
        json!({"root":root,"query":"cancel","noSync":true}),
    );
    let search = http.next();
    assert_eq!(search.route, "/v1/retrieve");
    assert_eq!(search.body["scope"], "code");
    for id in [1, 3] {
        hub.send(
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}),
        );
    }
    hub.send(json!({"jsonrpc":"2.0","id":2,"method":"ping"}));
    assert_eq!(hub.response()["id"], 2);
    sync.release.send(()).unwrap();
    search.release.send(()).unwrap();
    hub.check_reused_ids(&http, &root);
    hub.finish();
    assert!(http.requests.try_recv().is_err());
}

#[test]
fn eof_cancels_held_and_queued_remote_requests_with_bounded_exit() {
    let http = Http::new("/v1/retrieve");
    let fixture = Fixture::new();
    // Leave time for the four held HTTP calls to expire before the EOF guard.
    let root = fixture.repo_with_timeout("repo", &http, false, 12_000);
    let mut hub = fixture.hub(None);
    for id in 1..=5 {
        hub.call(
            id,
            "keel_code_search",
            json!({"root":root,"query":"held","noSync":true}),
        );
    }
    let _held = [http.next(), http.next(), http.next(), http.next()];
    hub.finish();
    assert!(http.requests.try_recv().is_err());
}

#[test]
fn homeless_hub_attaches_per_call_watcher_and_preserves_lock_boundaries() {
    let http = Http::new("");
    let fixture = Fixture::new();
    let root = fixture.repo("repo", &http, true);
    let outside = fixture.repo("outside", &http, false);
    let mut hub = fixture.hub(None);
    hub.call(1, "keel_rules_list", json!({"root":root}));
    success(&hub.response());
    let initial = http.next();
    assert_eq!(initial.route, "/v1/sync/diff");
    fs::write(root.join("file.rs"), "edited\n").unwrap();
    let wanted = format!("{:x}", Sha256::digest(b"edited\n"));
    let deadline = Instant::now() + WAIT;
    loop {
        let request = http.next();
        if request.route == "/v1/sync/diff"
            && request.body["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|file| file["blobHash"] == wanted)
        {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    hub.finish();
    let mut locked = fixture.hub(Some(&root));
    locked.call(
        2,
        "keel_code_search",
        json!({"root":outside,"query":"blocked","noSync":true}),
    );
    assert_eq!(locked.response()["result"]["isError"], true);
    locked.call(3, "keel_rules_list", json!({"root":outside}));
    assert_eq!(locked.response()["result"]["isError"], true);
    locked.finish();
    assert!(http.requests.try_iter().all(|request| {
        request.body["rootPath"]
            .as_str()
            .is_none_or(|path| !path.ends_with("outside"))
    }));
}

#[test]
fn eof_stops_an_inflight_dynamic_watcher() {
    let http = Http::new("/v1/sync/diff");
    let fixture = Fixture::new();
    let root = fixture.repo_with_timeout("repo", &http, true, 12_000);
    let mut hub = fixture.hub(None);
    hub.call(1, "keel_rules_list", json!({"root":root}));
    success(&hub.response());
    let _held = http.next();
    hub.finish();
    assert!(http.requests.try_recv().is_err());
}

#[test]
fn cancelled_status_and_semantic_memory_do_not_emit_stale_responses() {
    let http = Http::new("/v1/");
    let fixture = Fixture::new();
    let root = fixture.repo("repo", &http, false);
    let mut hub = fixture.hub(Some(&root));
    hub.call(1, "keel_code_status", json!({"root":root}));
    hub.call(
        2,
        "keel_mem_search",
        json!({"root":root,"semantic":true,"query":"held","noSync":true}),
    );
    let held = [http.next(), http.next()];
    for id in [1, 2] {
        hub.send(
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}),
        );
    }
    hub.send(json!({"jsonrpc":"2.0","id":3,"method":"ping"}));
    assert_eq!(hub.response()["id"], 3);
    for request in held {
        request.release.send(()).unwrap();
    }
    hub.check_reused_ids(&http, &root);
    hub.call(
        4,
        "keel_mem_search",
        json!({"root":root,"semantic":true,"scope":"all","query":"blocked","noSync":true}),
    );
    let reply = hub.response();
    assert_eq!(reply["id"], 4);
    assert_eq!(reply["result"]["isError"], true);
    hub.finish();
    assert!(http.requests.try_recv().is_err());
}

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File, FileTimes};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};
use tempfile::TempDir;

#[path = "support/wait.rs"]
mod wait;

const BIN: &str = env!("CARGO_BIN_EXE_keel");
const TOOLS: [&str; 17] = [
    "keel_rules_list",
    "keel_rules_match",
    "keel_rules_check",
    "keel_task_list",
    "keel_task_create",
    "keel_task_show",
    "keel_verify",
    "keel_mem_search",
    "keel_mem_sessions",
    "keel_mem_show",
    "keel_rules_add",
    "keel_task_update",
    "keel_hotspots",
    "keel_rules_show",
    "keel_context",
    "keel_code_search",
    "keel_code_status",
];

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    home: PathBuf,
    env_dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        // Use a consistent physical path spelling in synthetic transcripts and root requests.
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let root = base.join("sample repo");
        let home = base.join("fake home");
        let env_dir = base.join("extra env notes");
        for path in [&root, &home, &env_dir] {
            fs::create_dir(path).unwrap();
        }
        Self {
            _temp: temp,
            root,
            home,
            env_dir,
        }
    }

    fn server(&self, cwd: &Path, explicit_root: bool) -> Server {
        self.launch(cwd, explicit_root, false)
    }

    fn launch(&self, cwd: &Path, explicit_root: bool, lock: bool) -> Server {
        self.launch_with_env(cwd, explicit_root, lock, &[])
    }

    fn launch_with_env(
        &self,
        cwd: &Path,
        explicit_root: bool,
        lock: bool,
        env: &[(&str, &str)],
    ) -> Server {
        self.launch_with_policy(cwd, explicit_root, lock, env, None)
    }

    fn launch_with_policy(
        &self,
        cwd: &Path,
        explicit_root: bool,
        lock: bool,
        env: &[(&str, &str)],
        policy: Option<&str>,
    ) -> Server {
        let mut cmd = Command::new(BIN);
        cmd.arg("mcp");
        if let Some(policy) = policy {
            cmd.args(["--memory-scope", policy]);
        }
        if lock {
            cmd.arg("--lock-root");
        }
        if explicit_root {
            cmd.arg("--root").arg(&self.root);
        }
        let mut child = cmd
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("appdata"))
            .env("LOCALAPPDATA", self.home.join("cache"))
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env("KEEL_CEILING_DIRS", self._temp.path())
            .env("KEEL_MEM_DIRS", &self.env_dir)
            .env_remove("KEEL_MEM_EXCLUDE_SESSION")
            .env_remove("CLAUDE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Server {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            next_id: 0,
        }
    }

    fn start(&self) -> Server {
        if !self.root.join(".keel/config.yaml").is_file() && !self.root.join(".git").exists() {
            git(&self.root, &["init", "-q"]);
        }
        self.server(&self.home, true)
    }
}

struct Server {
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    child: Child,
    next_id: u32,
}

impl Server {
    fn send(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().unwrap();
        input.write_all(bytes).unwrap();
        input.flush().unwrap();
    }

    fn response(&mut self) -> Value {
        let mut line = String::new();
        assert!(
            self.output.read_line(&mut line).unwrap() > 0,
            "server exited before replying"
        );
        assert!(line.ends_with('\n'), "not a complete frame: {line:?}");
        let frame: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("invalid stdout frame: {line:?}: {error}"));
        assert_eq!(frame["jsonrpc"], "2.0");
        frame
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let msg = json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params});
        self.send(format!("{msg}\n").as_bytes());
        let response = self.response();
        assert_eq!(response["id"], id);
        response
    }

    fn text(&mut self, name: &str, args: Value, failed: bool) -> String {
        let response = self.request("tools/call", json!({"name":name,"arguments":args}));
        assert!(response.get("error").is_none(), "{response}");
        let result = &response["result"];
        assert_eq!(
            result.get("isError"),
            failed.then_some(&Value::Bool(true)),
            "{result}"
        );
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
        assert_eq!(result["content"][0]["type"], "text");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }

    fn rooted(&mut self, name: &str, args: Value) -> Value {
        let reply = self.request("tools/call", json!({"name":name,"arguments":args}));
        assert!(reply.get("error").is_none(), "{reply}");
        let result = &reply["result"];
        assert!(result.get("isError").is_none(), "{result}");
        let value: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(result.get("root").is_none() && result.get("rootFallback").is_none());
        assert_eq!(
            result["_meta"],
            json!({
                "root": value["root"],
                "rootFallback": value["rootFallback"],
            })
        );
        assert!(value["root"].is_string() && value["rootFallback"].is_boolean());
        value
    }

    fn data(&mut self, name: &str, args: Value) -> Value {
        let mut result = self.rooted(name, args);
        if let Some(items) = result.get_mut("items") {
            return items.take();
        }
        let fields = result.as_object_mut().unwrap();
        fields.remove("root");
        fields.remove("rootFallback");
        result
    }

    fn finish(mut self) {
        drop(self.input.take());
        let mut extra = Vec::new();
        self.output.read_to_end(&mut extra).unwrap();
        assert!(
            extra.is_empty(),
            "unexpected stdout: {}",
            String::from_utf8_lossy(&extra)
        );
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn put(path: &Path, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn set_mtime(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .unwrap();
}

fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

#[test]
fn handshake_catalog_blank_lines_notifications_and_rpc_errors() {
    let fixture = Fixture::new();
    let mut server = fixture.start();
    let init = server.request("initialize", json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}));
    assert_eq!(
        init["result"],
        json!({"serverInfo":{"name":"keel","version":env!("CARGO_PKG_VERSION")},"protocolVersion":"2024-11-05","capabilities":{"tools":{}}})
    );
    server.send(b"\r\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n{\"method\":\"notifications/cancelled\",\"id\":7}\n");
    let list = server.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        TOOLS
    );
    let expected_keys: [&[&str]; 17] = [
        &["root"],
        &[
            "git",
            "includeBody",
            "includeGlobal",
            "includeLinked",
            "paths",
            "repos",
            "root",
        ],
        &["root", "stale"],
        &[
            "includeArchived",
            "includeLinked",
            "repos",
            "root",
            "status",
        ],
        &["repos", "root", "slug", "title"],
        &["id", "includeLinked", "repos", "root"],
        &[
            "base", "failFast", "gates", "git", "jobs", "linked", "outputMode", "plan", "record",
            "repos", "root", "staged", "task",
        ],
        &[
            "excludeSession",
            "includeActive",
            "includeWorktrees",
            "intent",
            "limit",
            "noSync",
            "perSession",
            "query",
            "repos",
            "role",
            "root",
            "scope",
            "semantic",
            "since",
            "source",
        ],
        &[
            "includeWorktrees",
            "limit",
            "repos",
            "root",
            "scope",
            "source",
        ],
        &[
            "after",
            "around",
            "before",
            "includeWorktrees",
            "limit",
            "root",
            "scope",
            "sessionId",
        ],
        &[
            "body", "force", "id", "paths", "root", "severity", "summary",
        ],
        &["action", "id", "repos", "root"],
        &["commits", "limit", "root"],
        &["id", "root"],
        &[
            "git",
            "hotspotLimit",
            "includeBody",
            "includeLinked",
            "paths",
            "repos",
            "root",
            "sessionLimit",
            "task",
        ],
        &["deep", "includeLinked", "lexical", "limit", "maxChars", "noSync", "paths", "query", "repos", "root"],
        &["root"],
    ];
    for (tool, keys) in tools.iter().zip(expected_keys) {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            keys
        );
    }
    assert_eq!(
        tools[3]["inputSchema"]["properties"]["status"]["enum"],
        json!(["open", "done"])
    );
    let output = &tools[6]["inputSchema"]["properties"]["outputMode"];
    assert_eq!(output["type"], "string");
    assert_eq!(output["enum"], json!(["compact", "full", "failures-only"]));
    for tool in &tools[7..9] {
        let properties = &tool["inputSchema"]["properties"];
        assert_eq!(
            properties["scope"]["enum"],
            json!(["project", "linked", "all"])
        );
        assert_eq!(properties["repos"]["items"]["type"], "string");
        assert_eq!(properties["includeWorktrees"]["default"], true);
        let source = &properties["source"];
        assert_eq!(
            source["enum"],
            json!([
                "keel",
                "claude",
                "codex",
                "opencode",
                "antigravity",
                "gemini",
                "custom"
            ])
        );
        assert!(
            source["description"]
                .as_str()
                .unwrap()
                .contains("tasks and rules")
        );
    }
    let search = &tools[7]["inputSchema"]["properties"];
    for index in [7, 15] {
        assert_eq!(tools[index]["inputSchema"]["properties"]["noSync"]["type"], "boolean");
        assert_eq!(tools[index]["inputSchema"]["properties"]["noSync"]["default"], false);
    }
    assert_eq!(search["excludeSession"]["type"], "string");
    assert_eq!(search["includeActive"]["type"], "boolean");
    assert_eq!(search["includeActive"]["default"], false);
    assert_eq!(
        server.request("tools/call", json!({}))["error"],
        json!({"code":-32602,"message":"Missing tool name"})
    );
    assert_eq!(
        server.request("elsewhere", Value::Null)["error"],
        json!({"code":-32601,"message":"Method not found: elsewhere"})
    );
    assert_eq!(
        server.text("unknown", json!({}), true),
        "Unknown tool: unknown"
    );
    for (name, arg, args) in [
        ("keel_task_create", "title", json!({"title":"   "})),
        ("keel_task_show", "id", json!({"id":4})),
        ("keel_mem_search", "query", json!({})),
    ] {
        assert_eq!(
            server.text(name, args, true),
            format!("Missing required string argument: {arg}")
        );
    }
    server.send(b"bad json\r\n\xff\n{}\n");
    for code in [-32700, -32700, -32600] {
        let frame = server.response();
        assert_eq!(frame["id"], Value::Null);
        assert_eq!(frame["error"]["code"], code);
    }
    assert_eq!(server.request("ping", Value::Null)["result"], json!({}));
    server.send(b"{\"jsonrpc\":\"1.0\",\"id\":3,\"method\":\"ping\"}\n");
    assert_eq!(server.response()["error"]["code"], -32600);
    server.finish();
}

#[test]
fn fast_query_arguments_are_typed_and_status_never_returns_credentials() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join(".keel/rules")).unwrap();
    fs::write(fixture.root.join(".keel/config.yaml"), "version: 1\n").unwrap();
    fs::write(fixture.root.join(".keel/config.local.yaml"), "context: {url: 'https://private-context.example.invalid', key: opaque-private-key, enabled: false, watch: false}\n").unwrap();
    let mut server = fixture.start();
    let status: Value = serde_json::from_str(&server.text("keel_code_status", json!({}), false)).unwrap();
    assert_eq!(status["configured"], false);
    assert_eq!(status["configSource"], json!({"url":"local", "key":"local"}));
    for value in [true, false] {
        let error = server.text("keel_code_search", json!({"query":"needle", "noSync":value}), true);
        assert!(error.contains("not configured"));
        let result: Value = serde_json::from_str(&server.text("keel_mem_search", json!({"query":"needle", "semantic":true, "noSync":value}), false)).unwrap();
        assert_eq!(result["mode"], "local");
    }
    for name in ["keel_code_search", "keel_mem_search"] {
        let error = server.text(name, json!({"query":"needle", "noSync":"true"}), true);
        assert!(error.contains("noSync"));
    }
    let local: Value = serde_json::from_str(&server.text("keel_mem_search", json!({"query":"needle", "noSync":true}), false)).unwrap();
    assert!(local.get("mode").is_none());
    assert!(local["items"].is_array());
    let output = status.to_string();
    assert!(!output.contains("opaque-private-key"));
    assert!(!output.contains("private-context.example.invalid"));
    assert!(!output.contains("config.local.yaml"));
}

#[test]
fn scoped_rules_include_staged_unstaged_untracked_and_global() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    git(root, &["init", "-q"]);
    put(&root.join("working.txt"), "base");
    put(&root.join("staged.txt"), "base");
    put(&root.join(".gitignore"), "ignored.txt\n");
    git(root, &["add", "."]);
    let tree = git(root, &["write-tree"]);
    let revision = git(
        root,
        &[
            "-c",
            "user.name=Keel Test",
            "-c",
            "user.email=test@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "fixture",
        ],
    );
    git(root, &["update-ref", "HEAD", &revision]);
    put(&root.join("staged.txt"), "staged");
    git(root, &["add", "staged.txt"]);
    put(&root.join("working.txt"), "working");
    put(&root.join("untracked space.txt"), "fresh");
    put(&root.join("ignored.txt"), "ignored");
    let dir = root.join(".keel/rules");
    put(&dir.join("index.md"), "# Not a rule");
    for (id, glob) in [
        ("direct", "src/**/test?.rs"),
        ("ignored", "ignored.txt"),
        ("staged", "staged.txt"),
        ("untracked", "untracked space.txt"),
        ("working", "working.txt"),
    ] {
        put(
            &dir.join(format!("{id}.md")),
            format!("---\nid: {id}\nsummary: {id}\npaths: ['{glob}']\n---\n"),
        );
    }
    put(
        &dir.join("global.md"),
        "---\nid: global\nsummary: Everywhere\nseverity: adr\n---\n",
    );
    let mut server = fixture.start();
    assert_eq!(
        server
            .data("keel_rules_list", json!({}))
            .as_array()
            .unwrap()
            .len(),
        6
    );
    let matched = server.data(
        "keel_rules_match",
        json!({"git":true,"paths":[".\\src\\test1.rs"],"includeGlobal":false}),
    );
    assert_eq!(
        matched["matched"]
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| rule["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["direct", "staged", "untracked", "working"]
    );
    assert_eq!(
        server.data("keel_rules_match", json!({}))["matched"][0],
        json!({"id":"global","file":".keel/rules/global.md","summary":"Everywhere","severity":"adr","paths":[],"global":true})
    );
    assert_eq!(
        server.data("keel_rules_check", json!({})),
        json!({"valid":true,"checked":6,"issues":[]})
    );
    put(
        &dir.join("zzz.md"),
        "---\nid: global\nseverity: typo\npaths: 7\n---\n",
    );
    let report: Value =
        serde_json::from_str(&server.text("keel_rules_check", json!({}), true)).unwrap();
    let issues = report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 4);
    assert_eq!(issues[0]["file"], ".keel/rules/zzz.md");
    assert_eq!(
        issues[0]["message"],
        "Duplicate rule id `global` (already defined in .keel/rules/global.md)."
    );
    assert_eq!(issues[1]["message"], "Missing non-empty `summary`.");
    assert_eq!(
        issues[2]["message"],
        "Invalid severity `typo` (expected invariant | guideline | adr)."
    );
    assert_eq!(
        issues[3]["message"],
        "`paths` must be an array of glob strings."
    );
    server.finish();
}

#[test]
fn linked_memory_ceiling_and_contracts_obey_operator_boundaries() {
    let fixture = Fixture::new();
    let peer = fixture.root.parent().unwrap().join("sdk");
    put(
        &peer.join(".keel/config.yaml"),
        "verify: {gates: [{name: schema, command: 'echo ok > ran'}]}",
    );
    put(
        &fixture.root.join(".keel/config.yaml"),
        "repos: [{name: sdk, path: ../sdk}]\ncontracts: [{name: api, changes: [src/**], verify: [sdk:schema]}]",
    );
    put(
        &fixture.home.join(".codex/sessions/peer.jsonl"),
        json!({"cwd":peer,"role":"user","text":"peerneedle"}).to_string(),
    );
    put(
        &fixture.home.join(".codex/sessions/other.jsonl"),
        json!({"cwd":fixture.env_dir,"role":"user","text":"peerneedle"}).to_string(),
    );
    let mut linked = fixture.launch_with_policy(&fixture.home, true, false, &[], Some("linked"));
    let hits = linked.data("keel_mem_search", json!({"query":"peerneedle"}));
    assert_eq!(hits.as_array().unwrap().len(), 1);
    let id = &hits[0]["sessionId"];
    assert_eq!(
        linked.data("keel_mem_show", json!({"sessionId":id}))["turns"][0]["text"],
        "peerneedle"
    );
    assert!(
        linked
            .text(
                "keel_mem_show",
                json!({"scope":"project","sessionId":id}),
                true
            )
            .contains("not found")
    );
    assert!(
        linked
            .text("keel_mem_sessions", json!({"scope":"all"}), true)
            .contains("policy")
    );
    linked.finish();
    let mut locked = fixture.launch(&fixture.home, true, true);
    assert!(
        locked
            .text("keel_verify", json!({}), true)
            .contains("locked root")
    );
    assert!(!peer.join("ran").exists());
    locked.finish();
}

#[test]
fn memory_policy_filters_all_entry_points_and_hits_open_at_the_right_turn() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    put(
        &root.join(".keel/config.yaml"),
        "version: 1\nverify: {gates: [{name: only, command: echo ok}]}",
    );
    let sessions = fixture.home.join(".codex/sessions");
    let mut lines = vec![json!({"type":"session_meta","payload":{"cwd":root}}).to_string()];
    lines.push(json!({"role":"user","text":"# AGENTS.md instructions for project"}).to_string());
    lines.push(json!({"role":"user","text":"Review SDK handoff"}).to_string());
    for i in 3..45 {
        lines.push(json!({"role":"assistant","text":format!("draft {i}")}).to_string());
    }
    lines.push(json!({"role":"assistant","text":"zebracobalt"}).to_string());
    put(&sessions.join("a.jsonl"), lines.join("\n"));
    put(
        &sessions.join("b.jsonl"),
        json!({"cwd":fixture.env_dir,"role":"user","text":"tigerpeach"}).to_string(),
    );
    put(&fixture.env_dir.join("outside.md"), "tigerpeach");
    let mut global = fixture.start();
    let b = global.data(
        "keel_mem_search",
        json!({"query":"tigerpeach","source":"codex"}),
    );
    let id = b[0]["sessionId"].as_str().unwrap();
    global.finish();
    let mut locked = fixture.launch(&fixture.home, true, true);
    assert_eq!(
        locked.data("keel_mem_search", json!({"query":"tigerpeach"})),
        json!([])
    );
    assert!(
        locked
            .text(
                "keel_mem_search",
                json!({"query":"tigerpeach","scope":"all"}),
                true
            )
            .contains("policy")
    );
    assert!(
        locked
            .text("keel_mem_show", json!({"sessionId":id}), true)
            .contains("not found")
    );
    let list = locked.data("keel_mem_sessions", json!({"source":"codex"}));
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["title"], "Review SDK handoff");
    let a = locked.data(
        "keel_mem_search",
        json!({"query":"zebracobalt","intent":"current"}),
    );
    assert_eq!(a[0]["turn"], 45);
    let shown = locked.data(
        "keel_mem_show",
        json!({"sessionId":a[0]["sessionId"],"around":45,"before":2,"after":0}),
    );
    assert_eq!(shown["startTurn"], 43);
    assert_eq!(shown["turns"][2]["text"], "zebracobalt");
    assert!(
        locked
            .text(
                "keel_mem_show",
                json!({"sessionId":a[0]["sessionId"],"around":46}),
                true
            )
            .contains("outside")
    );
    for paths in [json!("src/**"), json!(["src/**", null]), json!([" "])] {
        assert!(
            locked
                .text(
                    "keel_rules_add",
                    json!({"id":"bad","summary":"scope","paths":paths}),
                    true
                )
                .contains("paths")
        );
    }
    assert!(!root.join(".keel/rules/bad.md").exists());
    let plan = locked.data("keel_verify", json!({"plan":true}));
    assert_eq!(plan["executed"], 0);
    assert_eq!(plan["selected"][0]["name"], "only");
    let task = locked.data("keel_task_create", json!({"title":"handoff"}));
    let run = locked.data("keel_verify", json!({"task":task["id"],"record":true}));
    assert_eq!(run["acceptance"]["complete"], false);
    let context = locked.rooted(
        "keel_context",
        json!({"task":task["id"],"paths":["src/model.rs"]}),
    );
    assert_eq!(
        context["task"]["lastVerification"]["gates"]["self:only"],
        "passed"
    );
    locked.finish();
}

#[test]
fn tasks_round_trip_archive_filter_and_root_discovery() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    put(&root.join(".keel/config.yaml"), "version: 1");
    let nested = root.join("subdir/with-git");
    fs::create_dir_all(&nested).unwrap();
    put(&nested.join(".git"), "gitdir: unused");
    let mut server = fixture.server(&nested, false);
    let created = server.data(
        "keel_task_create",
        json!({"title":"  My task  ","slug":" 2026-12-02 / Long / TASK! "}),
    );
    let id = created["id"].as_str().unwrap();
    assert_eq!(&id[10..], "-long-task");
    assert_eq!(created["title"], "My task");
    assert_eq!(created["createdAt"], created["updatedAt"]);
    assert_eq!(created["specFile"], format!(".keel/tasks/{id}/spec.md"));
    let task_dir = root.join(created["dir"].as_str().unwrap());
    let meta: Value =
        serde_json::from_slice(&fs::read(task_dir.join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["status"], "open");
    assert!(meta.get("dir").is_none());
    let spec = fs::read_to_string(task_dir.join("spec.md")).unwrap();
    let show = server.data("keel_task_show", json!({"id":id}));
    assert_eq!(show["spec"], spec);
    assert!(spec.contains("## Open Questions"));
    assert!(show.get("openQuestions").is_none());
    assert!(spec.contains("## Acceptance Criteria\n\n- [ ]"));
    let spec = format!("{spec}\n## Open Questions\n- [ ] Format?\n- [x] Scope\n");
    put(&task_dir.join("spec.md"), &spec);
    let questions = json!([{"text":"Format?","resolved":false},{"text":"Scope","resolved":true}]);
    assert_eq!(
        server.data("keel_task_show", json!({"id":id}))["openQuestions"],
        questions
    );
    let context = server.data(
        "keel_context",
        json!({"task":id,"git":false,"sessionLimit":0,"hotspotLimit":0}),
    );
    assert_eq!(context["task"]["openQuestions"], questions);
    let next = server.data(
        "keel_task_create",
        json!({"title":"New", "slug":"long-task"}),
    );
    assert_eq!(next["id"], format!("{id}-2"));
    let done = server.data("keel_task_update", json!({"id":id,"action":"done"}));
    assert!(done["openQuestionsHint"].as_str().unwrap().contains("1"));
    let hint = done["distillHint"].as_str().unwrap();
    assert!(hint.contains("`keel verify`") && hint.contains("`keel rules add --paths`"));
    assert!(!hint.contains("Hotspots:"));
    let still_on_disk: Value =
        serde_json::from_slice(&fs::read(task_dir.join("meta.json")).unwrap()).unwrap();
    assert_eq!(still_on_disk["status"], "done");
    assert!(still_on_disk.get("distillHint").is_none());
    assert!(still_on_disk.get("openQuestionsHint").is_none());
    assert!(created.get("distillHint").is_none());
    assert!(
        server
            .data("keel_task_show", json!({"id":id}))
            .get("distillHint")
            .is_none()
    );
    assert!(
        server.data("keel_task_list", json!({"status":"done"}))[0]
            .get("distillHint")
            .is_none()
    );
    for action in ["reopen", "archive"] {
        assert!(
            server
                .data("keel_task_update", json!({"id":id,"action":action}))
                .get("distillHint")
                .is_none()
        );
    }
    assert!(
        server
            .text("keel_task_list", json!({"status":"ignored"}), true)
            .contains("status")
    );
    assert_eq!(server.data("keel_task_list", json!({})), json!([next]));
    assert_eq!(
        server.data("keel_task_list", json!({"status":"done"})),
        json!([])
    );
    let archived = server.data(
        "keel_task_list",
        json!({"status":"done","includeArchived":true}),
    );
    assert_eq!(archived[0]["dir"], format!(".keel/tasks/archive/{id}"));
    assert_eq!(
        server.text("keel_task_show", json!({"id":id}), true),
        format!("Task not found: {id}")
    );
    assert_eq!(
        server.data("keel_task_show", json!({"id":format!("archive/{id}")}))["spec"],
        spec
    );
    server.finish();
}

#[test]
fn stdio_tools_keep_working_across_claude_init_ablate_and_restore() {
    let fixture = Fixture::new();
    let run = |args: &[&str]| {
        let output = Command::new(BIN)
            .current_dir(&fixture.root)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("KEEL_CEILING_DIRS", fixture._temp.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let mut server = fixture.start();
    run(&["init", "--claude", "--no-skills"]);
    let claude = fixture.root.join("CLAUDE.md");
    assert!(claude.is_file());
    let before = server.data("keel_rules_list", json!({}));
    let task = server.data("keel_task_create", json!({"title":"Claude entry test"}));
    let state = fixture.root.parent().unwrap().join("state");
    let state = state.to_str().unwrap();
    run(&["ablate", "--state-dir", state]);
    assert!(!claude.exists());
    assert_eq!(server.data("keel_task_list", json!({})), json!([]));
    run(&["restore", "--state-dir", state]);
    assert!(claude.is_file());
    assert_eq!(server.data("keel_rules_list", json!({})), before);
    assert_eq!(server.data("keel_task_list", json!({})), json!([task]));
    server.finish();
}

#[test]
fn verify_captures_both_streams_honors_cwd_subset_order_and_fail_fast() {
    let fixture = Fixture::new();
    let mut server = fixture.start();
    let empty = server.data("keel_verify", json!({}));
    assert_eq!(empty["passed"], true);
    assert_eq!(empty["gates"], json!([]));
    assert!(empty["wallMs"].is_u64());
    put(&fixture.root.join("work dir/marker.txt"), "from-cwd");
    let read = if cfg!(windows) {
        "type marker.txt"
    } else {
        "cat marker.txt"
    };
    let fail = if cfg!(windows) {
        "echo stdout&echo stderr 1>&2&exit /b 7"
    } else {
        "echo stdout; echo stderr >&2; exit 7"
    };
    let file = fixture.root.join(".keel/config.yaml");
    put(
        &file,
        format!(
            "verify:\n  gates:\n    - name: first\n      command: {read}\n      cwd: 'work dir'\n    - name: broken\n      command: '{fail}'\n    - name: last\n      command: echo LAST\n    - name: bad-cwd\n      cwd: nonexistent\n      command: echo should-not-run\n"
        ),
    );
    for gates in [json!(["last", 2, "first"]), json!("first"), json!([" "])] {
        assert!(
            server
                .text("keel_verify", json!({"gates":gates}), true)
                .contains("gates")
        );
    }
    let subset = server.data("keel_verify", json!({"gates":["last","first"]}));
    assert_eq!(subset["gates"][0]["output"], "from-cwd");
    assert_eq!(subset["gates"][1]["output"], "LAST");
    let report: Value =
        serde_json::from_str(&server.text("keel_verify", json!({"failFast":true,"jobs":1}), true))
            .unwrap();
    assert_eq!(report["passed"], false);
    assert_eq!(report["gates"].as_array().unwrap().len(), 2);
    let broken = &report["gates"][1];
    assert_eq!(broken["exitCode"], 7);
    assert_eq!(broken["passed"], false);
    assert_eq!(broken["command"], fail);
    assert!(broken["durationMs"].is_u64());
    assert_eq!(
        broken["output"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["stdout", "stderr"]
    );
    let all: Value = serde_json::from_str(&server.text("keel_verify", json!({}), true)).unwrap();
    assert_eq!(all["gates"].as_array().unwrap().len(), 4);
    assert_eq!(all["gates"][3]["exitCode"], 1);
    assert_eq!(
        server.text("keel_verify", json!({"gates":["last","absent"]}), true),
        "Unknown verification gate(s): absent"
    );
    put(&file, "verify: [unclosed");
    assert!(!server.text("keel_verify", json!({}), true).is_empty());
    assert_eq!(server.request("ping", json!({}))["result"], json!({}));
    server.finish();
}

#[test]
fn memory_scans_only_valid_turns_all_sources_and_keeps_stable_top_k() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    let codex = fixture.home.join(".codex/sessions/2026/11/a session.jsonl");
    let claude = fixture.home.join(".claude/projects/work/session.jsonl");
    let opencode = fixture.home.join(".local/share/opencode/chat.jsonl");
    let custom = root.join("local notes/memo.md");
    let extra = fixture.env_dir.join("extra.jsonl");
    let artifact = root.join(".keel/tasks/task/research/decision.md");
    put(
        &root.join(".keel/config.yaml"),
        "memory: {sources: ['local notes', './local notes', 'missing directory']}\n",
    );
    put(&artifact, "# Design\nalpha");
    put(&custom, "# Notes\nalpha beta beta");
    put(
        &extra,
        r#"{"role":"human","text":"Alpha beta env","created_at":"E"}"#,
    );
    put(&opencode, r#"{"role":"model","text":"beta beta"}"#);
    put(
        &claude,
        r#"{"timestamp":"C","message":{"role":"user","content":[{"text":"alpha"},"beta claude"]}}"#,
    );
    let mut bytes = b"corrupt\n{\"role\":\"user\",\"text\":\"\xff\"}\n".to_vec();
    bytes.extend_from_slice(
        br#"{"payload":{"role":"assistant","content":"alpha"}}
{"payload":{"role":"user","content":"alpha beta codex"},"timestamp":"X"}
{"payload":{"role":"assistant","content":"alpha beta second"}}
{"role":"tool","text":"do not count"}"#,
    );
    put(&codex, bytes);
    put(&root.join("local notes/unreadable.md"), [255]);
    put(
        &root.join("local notes/only-invalid.jsonl"),
        "null\n{}\n{\"role\":\"system\",\"text\":\"alpha\"}\n",
    );
    put(
        &fixture
            .home
            .join(".codex/sessions/too/deep/for/the/cli/limit/x.jsonl"),
        r#"{"role":"user","text":"wrong depth"}"#,
    );
    for (index, path) in [&artifact, &custom, &extra, &claude, &opencode, &codex]
        .into_iter()
        .enumerate()
    {
        set_mtime(path, 1_700_000_000 + index as u64);
    }
    let mut server = fixture.start();
    let sessions = server.data("keel_mem_sessions", json!({}));
    let sessions = sessions.as_array().unwrap();
    assert_eq!(sessions.len(), 7);
    assert_eq!(sessions[0]["title"], "wrong depth");
    let sessions = &sessions[1..];
    assert_eq!(sessions[0]["source"], "codex");
    assert_eq!(sessions[0]["turnCount"], 3);
    assert_eq!(sessions[0]["title"], "alpha beta codex");
    assert_eq!(sessions[0]["updatedAt"], "2023-11-14T22:13:25.000Z");
    let native = codex.to_string_lossy();
    #[cfg(windows)]
    let native = native.replace('/', "\\");
    let hash = format!("{:x}", Sha256::digest(native.as_bytes()));
    assert_eq!(
        sessions[0]["id"],
        format!("codex:a-session-{}", &hash[..10])
    );
    assert_eq!(sessions[5]["file"], ".keel/tasks/task/research/decision.md");
    assert!(
        sessions
            .iter()
            .all(|session| !session["file"].as_str().unwrap().contains('\\'))
    );
    let hits = server.data(
        "keel_mem_search",
        json!({"query":" ALPHA  beta ","limit":4.75}),
    );
    let hits = hits.as_array().unwrap();
    assert_eq!(hits.len(), 4);
    assert_eq!(hits[0]["source"], "custom");
    assert!(hits[0]["score"].as_f64().unwrap() > 0.0);
    assert_eq!(hits[1]["snippet"], "Alpha beta env");
    let complete = server.data(
        "keel_mem_search",
        json!({"query":" ALPHA  beta ","limit":30}),
    );
    let complete = complete.as_array().unwrap();
    assert_eq!(hits, &complete[..4]);
    let codex_hit = complete
        .iter()
        .find(|hit| hit["sessionId"] == sessions[0]["id"])
        .unwrap();
    assert_eq!(codex_hit["snippet"], "alpha beta codex");
    assert_eq!(codex_hit["timestamp"], "X");
    assert!(
        complete
            .iter()
            .any(|hit| hit["snippet"] == "alpha beta claude")
    );
    assert_eq!(
        server.data("keel_mem_search", json!({"source":"custom","query":"env"}))[0]["timestamp"],
        "E"
    );
    assert_eq!(
        server.data("keel_mem_sessions", json!({"source":"keel","limit":1})),
        json!([sessions[5]])
    );
    for (name, args) in [
        (
            "keel_mem_search",
            json!({"query":"alpha","source":"task","limit":0}),
        ),
        ("keel_mem_sessions", json!({"source":"docs","limit":0})),
    ] {
        let error = server.text(name, args, true);
        assert!(error.contains("keel, claude, codex, opencode, antigravity, gemini, custom"));
        assert!(error.contains("Tasks and rules use `keel`"));
    }
    assert_eq!(
        server.data("keel_mem_search", json!({"query":"alpha","limit":-2})),
        json!([])
    );
    server.finish();
}

#[test]
fn memory_search_session_exclusions_are_per_call_over_stdio() {
    let fixture = Fixture::new();
    let cwd = &fixture.root;
    put(
        &fixture
            .home
            .join(".codex/sessions/rollout-active-thread.jsonl"),
        json!({"role":"user","text":"needle needle active","cwd":cwd}).to_string(),
    );
    let history = [
        json!({"role":"user","text":"needle historical","cwd":cwd}),
        json!({"role":"assistant","text":r#"Tool input: {"name":"keel_mem_search","arguments":{"query":"needle"}} echoes needle needle needle"#}),
        json!({"role":"assistant","text":"needle needle evidence"}),
    ].map(|value| value.to_string()).join("\n");
    put(&fixture.home.join(".codex/sessions/history.jsonl"), history);
    put(&cwd.join(".keel/rules/kept.md"), "needle repository rule");
    put(&cwd.join(".keel/config.yaml"), "version: 1");
    let mut server = fixture.launch_with_env(
        &fixture.home,
        true,
        false,
        &[
            ("CODEX_THREAD_ID", "active-thread"),
            ("KEEL_MEM_EXCLUDE_SESSION", "kept"),
        ],
    );
    let defaults = server.data("keel_mem_search", json!({"query":"needle"}));
    assert_eq!(defaults.as_array().unwrap().len(), 2);
    assert_eq!(defaults[0]["snippet"], "needle needle evidence");
    assert!(defaults[1]["score"].as_f64().unwrap() > 0.0);
    assert_eq!(defaults[1]["source"], "keel");
    let id = defaults[0]["sessionId"].as_str().unwrap();
    let suffix = id.rsplit_once('-').unwrap().1;
    for exclusion in [id, suffix] {
        assert_eq!(
            server.data(
                "keel_mem_search",
                json!({"query":"needle","source":"codex","excludeSession":exclusion})
            ),
            json!([])
        );
    }
    let included = server.data(
        "keel_mem_search",
        json!({"query":"needle","source":"codex","includeActive":true}),
    );
    assert_eq!(included.as_array().unwrap().len(), 2);
    assert!(
        included
            .as_array()
            .unwrap()
            .iter()
            .any(|hit| hit["snippet"] == "needle needle active")
    );
    let excluded = server.data("keel_mem_search", json!({"query":"needle","source":"codex","includeActive":true,"excludeSession":"active-thread"}));
    assert_eq!(excluded.as_array().unwrap().len(), 1);
    assert_eq!(excluded[0]["sessionId"], id);
    assert_eq!(excluded[0]["snippet"], "needle needle evidence");
    assert_eq!(
        server.data("keel_mem_show", json!({"sessionId":id}))["summary"]["turnCount"],
        3
    );
    server.finish();
}

#[test]
fn cli_diagnostics_do_not_write_stdout() {
    for (args, success) in [
        (vec!["--help"], true),
        (vec!["--version"], true),
        (vec!["--root"], false),
        (vec!["--other"], false),
    ] {
        let result = Command::new(BIN).args(&args).output().unwrap();
        assert_eq!(result.status.success(), success, "{args:?}");
        assert_eq!(result.stdout.is_empty(), !success);
        assert_eq!(result.stderr.is_empty(), success);
    }
}

#[test]
fn native_server_stays_responsive_after_a_gate_tree_times_out() {
    let fixture = Fixture::new();
    put(
        &fixture.root.join("watch.cjs"),
        r#"const { spawn } = require('node:child_process');
const child = "console.log('ready'); setTimeout(() => console.log('survived'), 60_000)";
spawn(process.execPath, ['-e', child], {stdio: 'inherit'});"#,
    );
    put(
        &fixture.root.join(".keel/config.yaml"),
        "verify:\n  gates:\n  - {name: watch, command: 'node watch.cjs', timeoutMs: 12000}\n  - {name: after, command: 'echo ok'}",
    );
    let mut server = fixture.start();
    let report: Value =
        serde_json::from_str(&server.text("keel_verify", json!({"failFast":true,"jobs":1}), true))
            .unwrap();
    let gate = &report["gates"][0];
    assert_eq!(report["gates"].as_array().unwrap().len(), 1);
    assert_eq!(gate["exitCode"], 124);
    assert_eq!(gate["timedOut"], true);
    // Only the descendant writes to the inherited pipe. It must start and
    // then die with the rest of the group, before it can print "survived".
    assert_eq!(gate["output"], "ready\n[timed out after 12000ms]");
    assert!(gate["durationMs"].as_u64().unwrap() < 30_000);
    assert_eq!(server.request("ping", json!({}))["result"], json!({}));
    assert_eq!(
        server.data("keel_verify", json!({"gates":["after"]}))["gates"][0]["output"],
        "ok"
    );
    server.finish();
}

#[test]
fn incremental_verify_and_stale_rules_are_opt_in_over_stdio() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    git(root, &["init", "-q"]);
    put(
        &root.join(".keel/config.yaml"),
        "verify:\n  gates:\n    - {name: api, command: echo api, paths: [api/**]}\n    - {name: ui, command: echo ui, paths: [ui/**]}\n    - {name: all, command: echo all}\n",
    );
    put(
        &root.join(".keel/rules/scoped.md"),
        "---\nid: scope\nsummary: Scoped\npaths: [api/**]\n---\nScoped reason",
    );
    let mut server = fixture.start();
    let normal = server.data("keel_rules_check", json!({}));
    assert!(normal.get("warnings").is_none());
    let stale = server.data("keel_rules_check", json!({"stale":true}));
    assert_eq!(stale["valid"], true);
    assert_eq!(stale["warnings"].as_array().unwrap().len(), 1);
    let none = server.data("keel_verify", json!({"git":true}));
    assert_eq!(none["skipped"], json!(["api", "ui"]));
    put(&root.join("api/文.txt"), "change");
    assert_eq!(
        server.data("keel_rules_check", json!({"stale":true}))["warnings"],
        json!([])
    );
    let matched = server.data("keel_verify", json!({"git":true}));
    assert_eq!(matched["skipped"], json!(["ui"]));
    assert_eq!(matched["gates"][0]["name"], "api");
    assert_eq!(matched["gates"][1]["name"], "all");
    let explicit = server.data("keel_verify", json!({"git":true,"gates":["ui"]}));
    assert_eq!(explicit["gates"][0]["name"], "ui");
    assert!(explicit.get("skipped").is_none());
    server.finish();
}

#[test]
fn one_server_completes_write_read_cycles_across_repositories_without_leakage() {
    let fixture = Fixture::new();
    let other = fixture._temp.path().join("repo-b");
    put(&other.join(".keel/config.yaml"), "version: 1");
    put(&fixture.root.join(".keel/config.yaml"), "version: 1");
    let mut server = fixture.server(&fixture.home, false);
    for name in [
        "keel_verify",
        "keel_task_create",
        "keel_task_update",
        "keel_rules_add",
    ] {
        assert!(
            server
                .text(name, json!({}), true)
                .contains("pointing to the repository")
        );
    }
    assert!(!fixture.home.join(".keel").exists());
    server.request("initialize",json!({"workspaceFolders":[{"uri":url::Url::from_directory_path(&fixture.root).unwrap().as_str()}]}));
    server.data("keel_rules_add", json!({"id":"Rule A","summary":"only A","severity":"adr","paths":["src/**"],"body":"precise note"}));
    assert!(
        server
            .text(
                "keel_rules_add",
                json!({"id":"rule-a","summary":"old"}),
                true
            )
            .contains("exists")
    );
    assert_eq!(
        server.data(
            "keel_rules_add",
            json!({"id":"rule-a","summary":"updated","force":true})
        )["summary"],
        "updated"
    );
    assert_eq!(
        server.data("keel_rules_list", json!({"root":other})),
        json!([])
    );
    let task = server.data("keel_task_create", json!({"root":other,"title":"Unique B"}));
    let id = &task["id"];
    assert_eq!(server.data("keel_task_list", json!({})), json!([]));
    for (action, status) in [("done", "done"), ("reopen", "open"), ("archive", "done")] {
        assert_eq!(
            server.data(
                "keel_task_update",
                json!({"root":other,"id":id,"action":action})
            )["status"],
            status
        );
    }
    assert!(
        server
            .text(
                "keel_task_update",
                json!({"id":"../other","action":"done","root":other}),
                true
            )
            .contains("Task not found")
    );
    let hits = server.data(
        "keel_mem_search",
        json!({"root":other,"scope":"project","source":"keel","query":"Unique B"}),
    );
    let session = hits[0]["sessionId"].as_str().unwrap();
    let show = server.data(
        "keel_mem_show",
        json!({"root":other,"sessionId":&session[session.len()-10..]}),
    );
    assert_eq!(show["summary"]["id"], session);
    assert!(
        show["turns"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Unique B")
    );
    assert_eq!(
        server.data("keel_hotspots", json!({"root":other})),
        json!([])
    );
    server.finish();
}

#[test]
fn stdio_locked_root_rejects_siblings_and_invalid_paths_without_writes() {
    let fixture = Fixture::new();
    put(&fixture.root.join(".keel/rules/index.md"), "# Index");
    put(&fixture.root.join(".keel/config.yaml"), "version: 1");
    let mut server = fixture.launch(&fixture.home, true, true);
    server.request(
        "initialize",
        json!({"rootUri":url::Url::from_directory_path(&fixture.home).unwrap().as_str()}),
    );
    for root in [
        &fixture.home,
        &fixture.root.join("missing"),
        &fixture.root.join(".keel/rules/index.md"),
    ] {
        let error = server.text(
            "keel_rules_add",
            json!({"root":root,"id":"bad","summary":"outside"}),
            true,
        );
        assert!(
            error.contains("locked root") || error.contains("Invalid root directory"),
            "{error}"
        );
    }
    let sibling = fixture._temp.path().join("sibling");
    put(&sibling.join(".keel/config.yaml"), "version: 1");
    put(
        &fixture.root.join(".keel/config.yaml"),
        "repos: [{name: sibling, path: ../sibling}]",
    );
    for (tool, args) in [
        (
            "keel_task_create",
            json!({"title":"blocked","repos":["sibling"]}),
        ),
        ("keel_task_list", json!({"includeLinked":true})),
        ("keel_verify", json!({"repos":[sibling]})),
        (
            "keel_mem_search",
            json!({"query":"synthetic","scope":"linked"}),
        ),
    ] {
        assert!(server.text(tool, args, true).contains("locked root"));
    }
    assert!(!fixture.root.join(".keel/tasks").exists() && !sibling.join(".keel/tasks").exists());
    server.data(
        "keel_task_create",
        json!({"root":fixture.root.join(".keel"),"title":"Inside"}),
    );
    assert!(!fixture.home.join(".keel").exists());
    assert_eq!(
        server
            .data("keel_task_list", json!({}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.finish();
}

#[test]
fn bounded_results_across_many_files_and_a_large_transcript() {
    let fixture = Fixture::new();
    for index in 0..64 {
        let path = fixture.env_dir.join(format!("s-{index:03}.jsonl"));
        let ordinary = format!("{{\"role\":\"user\",\"text\":\"needle {index}\"}}\n");
        put(&path, ordinary.repeat(128));
        set_mtime(&path, 1_700_000_000 + index);
    }
    let large = fixture.env_dir.join("large.jsonl");
    let mut file = File::create(&large).unwrap();
    for _ in 0..20_000 {
        writeln!(
            file,
            "{{\"type\":\"event\",\"payload\":{{\"kind\":\"not a turn\"}}}}"
        )
        .unwrap();
    }
    writeln!(
        file,
        "{{\"role\":\"user\",\"text\":\"needle second term\"}}"
    )
    .unwrap();
    drop(file);
    set_mtime(&large, 1_699_999_999);
    let mut server = fixture.start();
    let sessions = server.data("keel_mem_sessions", json!({"source":"custom"}));
    assert_eq!(sessions.as_array().unwrap().len(), 20);
    assert_eq!(sessions[0]["turnCount"], 128);
    let hits = server.data(
        "keel_mem_search",
        json!({"source":"custom","query":"needle second"}),
    );
    assert_eq!(hits.as_array().unwrap().len(), 15);
    assert_eq!(hits[0]["snippet"], "needle second term");
    assert!(hits[0]["score"].as_f64().unwrap() > 0.0);
    for (hit, index) in hits.as_array().unwrap()[1..].iter().zip((50..=63).rev()) {
        assert_eq!(hit["snippet"], format!("needle {index}"));
    }
    server.finish();
}

#[cfg(unix)]
#[test]
fn inaccessible_directories_do_not_hide_readable_siblings() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let locked = fixture.env_dir.join("locked");
    put(&locked.join("a.md"), "inside");
    put(&fixture.env_dir.join("b.md"), "outside");
    let original = fs::metadata(&locked).unwrap().permissions();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let inaccessible = fs::read_dir(&locked).is_err();
    let mut server = fixture.start();
    let sessions = server.data("keel_mem_sessions", json!({"source":"custom"}));
    fs::set_permissions(&locked, original).unwrap();
    assert!(
        sessions
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["title"] == "outside")
    );
    if inaccessible {
        assert_eq!(sessions.as_array().unwrap().len(), 1);
    }
    server.finish();
}

fn root_text(path: &Path) -> String {
    #[cfg(windows)]
    let path = dunce::canonicalize(path).unwrap();
    #[cfg(not(windows))]
    let path = fs::canonicalize(path).unwrap();
    path.to_string_lossy().replace('\\', "/")
}

#[test]
fn initialized_workspaces_infer_and_group_paths_but_respect_pins() {
    let fixture = Fixture::new();
    let b = fixture._temp.path().join("project B");
    put(&fixture.root.join(".keel/config.yaml"), "version: 1");
    put(&b.join(".keel/config.yaml"), "version: 1");
    put(
        &fixture.home.join(".keel/tasks/synthetic.txt"),
        "orphan: no config",
    );
    for root in [&fixture.root, &b] {
        put(
            &root.join(".keel/rules/hit.md"),
            "---\nid: hit\nsummary: scoped\npaths: [src/**]\n---\n",
        );
    }
    let a_path = fixture.root.join("src/main.rs");
    let b_path = b.join("src/main.rs");
    let mut server = fixture.server(&fixture.home, false);
    let outside = server.rooted("keel_rules_list", json!({}));
    assert_eq!(outside["rootFallback"], true);
    assert_eq!(outside["root"], root_text(&fixture.home));
    server.request("initialize", json!({
        "rootUri": url::Url::from_directory_path(&fixture.root).unwrap().to_string(),
        "workspaceFolders": [ {"uri":url::Url::from_directory_path(&fixture.root).unwrap().to_string()},
                              {"uri":url::Url::from_directory_path(&b).unwrap().to_string()} ]
    }));
    server.send(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
    assert_eq!(
        server.rooted("keel_rules_list", json!({}))["root"],
        root_text(&fixture.root)
    );
    let ambiguous = server.text(
        "keel_task_create",
        json!({"title":"no guessed write"}),
        true,
    );
    assert!(ambiguous.contains(&root_text(&fixture.root)) && ambiguous.contains(&root_text(&b)));
    let inferred = server.rooted("keel_rules_match", json!({"paths":[b_path]}));
    assert_eq!(inferred["root"], root_text(&b));
    assert_eq!(inferred["matched"][0]["id"], "hit");
    let grouped = server.rooted("keel_rules_match", json!({"paths":[a_path,b_path]}));
    assert_eq!(grouped["projects"].as_array().unwrap().len(), 2);
    for (index, root) in [&fixture.root, &b].into_iter().enumerate() {
        assert_eq!(grouped["projects"][index]["root"], root_text(root));
        assert_eq!(
            grouped["projects"][index]["targets"],
            json!(["src/main.rs"])
        );
        assert_eq!(grouped["projects"][index]["matched"][0]["id"], "hit");
    }
    assert!(
        server
            .text(
                "keel_rules_match",
                json!({"root":fixture.root,"paths":[b_path]}),
                true
            )
            .contains("outside the selected repository")
    );
    assert!(
        server
            .text(
                "keel_rules_match",
                json!({"paths":[fixture.home.join("file.rs")]}),
                true
            )
            .contains("No repository marker")
    );
    let task = server.rooted(
        "keel_task_create",
        json!({"root":b,"title":"explicit only","repos":[fixture.root]}),
    );
    assert_eq!(task["root"], root_text(&b));
    assert!(b.join(task["dir"].as_str().unwrap()).is_dir());
    assert!(!fixture.root.join(".keel/tasks").exists());
    assert!(fixture.home.join(".keel/tasks/synthetic.txt").is_file());
    let listed = server.rooted("keel_task_list", json!({"includeLinked":true}));
    assert_eq!(listed["items"][0]["root"], root_text(&b));
    let shown = server.rooted(
        "keel_task_show",
        json!({"id":task["id"], "includeLinked":true}),
    );
    assert_eq!(shown["root"], root_text(&b));
    assert!(
        shown["spec"]
            .as_str()
            .unwrap()
            .contains("## Linked Repositories")
    );
    let reports = server.rooted("keel_verify", json!({"linked":true}));
    assert_eq!(reports["repos"].as_array().unwrap().len(), 2);
    assert_eq!(reports["repos"][1]["root"], root_text(&b));
    let memories = server.rooted(
        "keel_mem_search",
        json!({"query":"explicit only","scope":"linked","source":"keel"}),
    );
    assert!(memories["items"].as_array().unwrap().iter().any(|item| {
        item["file"]
            .as_str()
            .is_some_and(|file| file.starts_with(&root_text(&b)))
    }));
    server.finish();
}

#[test]
fn stdio_memory_worktrees_are_default_opt_out_and_lock_aware() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    put(&root.join(".keel/config.yaml"), "version: 1");
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    let tree = git(root, &["write-tree"]);
    let rev = git(
        root,
        &[
            "-c",
            "user.name=Keel Test",
            "-c",
            "user.email=test@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "synthetic worktree baseline",
        ],
    );
    git(root, &["update-ref", "HEAD", &rev]);
    let sibling = root.parent().unwrap().join("sibling-worktree");
    git(
        root,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            &rev,
        ],
    );
    put(
        &fixture.home.join(".codex/sessions/worktree-fixture.jsonl"),
        format!(
            "{}\n",
            json!({"payload":{"role":"user","text":"synthetic sibling fixture marker","cwd":root}})
        ),
    );
    let mut server = fixture.server(&fixture.home, false);
    let search =
        json!({"root":sibling,"query":"sibling fixture marker","source":"codex","scope":"project"});
    let hits = server.rooted("keel_mem_search", search.clone());
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    let mut disabled = search;
    disabled["includeWorktrees"] = json!(false);
    assert_eq!(
        server.rooted("keel_mem_search", disabled)["items"],
        json!([])
    );
    let sessions = json!({"root":sibling,"source":"codex","scope":"project"});
    assert_eq!(
        server.rooted("keel_mem_sessions", sessions.clone())["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.finish();

    let mut locked = fixture.launch(&sibling, false, true);
    assert_eq!(
        locked.rooted("keel_mem_sessions", sessions)["items"],
        json!([])
    );
    locked.finish();
}

#[test]
fn context_rules_and_task_links_keep_stdio_metadata_and_writes_scoped() {
    let fixture = Fixture::new();
    let other = fixture.root.parent().unwrap().join("other");
    put(
        &fixture.root.join(".keel/config.yaml"),
        "version: 1\nrepos: [{name: other, path: ../other}, {name: missing, path: ../missing}]",
    );
    put(
        &fixture.root.join(".keel/rules/global.md"),
        "---\nid: global\nsummary: General guideline\n---\n\nKeep it scoped.\n",
    );
    put(&other.join(".keel/config.yaml"), "version: 1");
    put(
        &other.join(".keel/rules/other.md"),
        "---\nid: other\nsummary: Other guideline\n---\n\nTest the other repo.\n",
    );
    let mut server = fixture.server(&fixture.home, false);
    let fallback = server.rooted("keel_context", json!({}));
    assert_eq!(fallback["rootFallback"], true);
    assert_eq!(fallback["recentSessions"], json!([]));
    assert!(!fixture.home.join(".keel").exists());
    let task = server.rooted(
        "keel_task_create",
        json!({"root":fixture.root, "title":"Context task"}),
    );
    let id = task["id"].as_str().unwrap();
    let spec = fixture.root.join(task["specFile"].as_str().unwrap());
    let original = fs::read(&spec).unwrap();
    let linked = server.rooted(
        "keel_task_update",
        json!({"root":fixture.root, "id":id, "action":"link", "repos":["other","../other"]}),
    );
    assert_eq!(linked["repos"], json!(["other"]));
    let shown = server.rooted(
        "keel_rules_show",
        json!({"root":fixture.root, "id":"global"}),
    );
    assert_eq!(shown["body"], "Keep it scoped.");
    let matched = server.rooted(
        "keel_rules_match",
        json!({"root":fixture.root, "includeBody":true}),
    );
    assert_eq!(matched["matched"][0]["body"], "Keep it scoped.");
    let summary = server.rooted("keel_context", json!({
        "root":fixture.root, "includeLinked":true, "git":false, "sessionLimit":0, "hotspotLimit":0
    }));
    assert_eq!(summary["rootFallback"], false);
    assert_eq!(summary["openTasks"][0]["id"], id);
    assert_eq!(
        summary["matchedRules"]["projects"][1]["matched"][0]["body"],
        "Test the other repo."
    );
    assert_eq!(summary["skippedRepos"], json!(["missing"]));
    assert_eq!(summary["recentSessions"], json!([]));
    let unlink = server.rooted(
        "keel_task_update",
        json!({"root":fixture.root, "id":id, "action":"unlink", "repos":[other]}),
    );
    assert!(unlink.get("repos").is_none());
    assert_eq!(fs::read(spec).unwrap(), original);
    server.finish();

    let mut locked = fixture.launch(&fixture.home, true, true);
    assert!(
        locked
            .text(
                "keel_task_update",
                json!({"id":id,"action":"link","repos":["other"]}),
                true
            )
            .contains("locked root")
    );
    locked.finish();
}

#[test]
fn unresolved_roots_use_standard_mcp_metadata_without_legacy_fields() {
    let fixture = Fixture::new();
    let genuine = fixture.root.clone();
    let missing = fixture.root.join("missing");
    let mut server = fixture.server(&fixture.home, false);

    for args in [
        json!({"title":"bad root", "root":42}),
        json!({"title":"bad root", "root":null}),
        json!({"title":"missing root", "root":missing}),
        json!({"title":"implicit unmarked root"}),
    ] {
        let reply = server.request(
            "tools/call",
            json!({
                "name":"keel_task_create","arguments":args
            }),
        );
        let result = &reply["result"];
        assert_eq!(result["isError"], true);
        assert_eq!(result["_meta"], json!({"root": null}));
        assert!(result.get("root").is_none() && result.get("rootFallback").is_none());
    }

    put(&genuine.join(".keel/config.yaml"), "version: 1");
    let reply = server.request(
        "tools/call",
        json!({
            "name":"keel_task_create","arguments":{"root":genuine}
        }),
    );
    let result = &reply["result"];
    assert_eq!(result["isError"], true);
    assert_eq!(
        result["_meta"],
        json!({"root":root_text(&genuine), "rootFallback":false})
    );
    assert!(result.get("root").is_none() && result.get("rootFallback").is_none());
    assert!(!fixture.home.join(".keel").exists());
    assert!(!genuine.join(".keel/tasks").exists());
    server.finish();
}

#[test]
fn mcp_verify_cancellation_does_not_poison_the_next_request() {
    let fixture = Fixture::new();
    put(
        &fixture.root.join(".keel/config.yaml"),
        r#"verify:
  jobs: 1
  gates:
  - name: active
    command: >-
      node -e "require('node:fs').writeFileSync('gate-ready','ok');setTimeout(()=>{},60000)"
    timeoutMs: 90000
  - name: next
    command: echo independent
"#,
    );
    let later = fixture._temp.path().join("late-repo");
    put(
        &later.join(".keel/config.yaml"),
        r#"verify:
  gates:
  - name: active
    command: >-
      node -e "require('node:fs').writeFileSync('later-started','unexpected')"
  - name: next
    command: echo later
"#,
    );
    let mut server = fixture.start();
    let request = json!({"jsonrpc":"2.0","id":"review-cancel","method":"tools/call",
        "params":{"name":"keel_verify","arguments":{"gates":["active","next"],"repos":[later]}}});
    server.send(format!("{request}\n").as_bytes());
    wait::for_file(&fixture.root.join("gate-ready"));
    // Fill more than the old 16-frame queue before cancellation. The input
    // reader must still reach the notification while verification is running.
    for index in 0..32 {
        let ping = json!({"jsonrpc":"2.0","id":format!("queued-{index}"),"method":"ping"});
        server.send(format!("{ping}\n").as_bytes());
    }
    // Reads must complete before the long verification is cancelled.
    for index in 0..32 {
        let reply = server.response();
        assert_eq!(reply["id"], format!("queued-{index}"));
        assert_eq!(reply["result"], json!({}));
    }
    let read = server.rooted("keel_rules_list", json!({"root":later}));
    assert_eq!(read["items"], json!([]));

    let notification = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
        "params":{"requestId":"review-cancel"}});
    server.send(format!("{notification}\n").as_bytes());
    let response = server.response();
    assert_eq!(response["id"], "review-cancel");
    assert_eq!(response["result"]["isError"], true);
    let cancelled: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(cancelled["passed"], false);
    assert_eq!(cancelled["repos"].as_array().unwrap().len(), 1);
    assert_eq!(cancelled["skippedRepos"], json!(["late-repo"]));
    let gates = cancelled["repos"][0]["gates"].as_array().unwrap();
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0]["name"], "active");
    assert_eq!(gates[0]["cancelled"], true);
    assert_eq!(gates[0]["exitCode"], 130);
    assert!(gates[0]["durationMs"].as_u64().unwrap() < 30_000);
    assert!(!later.join("later-started").exists());

    let next = server.rooted("keel_verify", json!({"gates":["next"]}));
    assert_eq!(next["passed"], true);
    assert_eq!(next["gates"][0]["name"], "next");
    assert_eq!(next["gates"][0]["exitCode"], 0);
    server.finish();
}

#[test]
fn roots_list_requests_refresh_without_using_stale_or_unadvertised_roots() {
    let fixture = Fixture::new();
    let b = fixture._temp.path().join("root B");
    for root in [&fixture.root, &b] {
        put(&root.join(".keel/config.yaml"), "version: 1");
    }
    let mut server = fixture.server(&fixture.home, false);
    server.request(
        "initialize",
        json!({
            "capabilities":{"roots":{"listChanged":true}},
            "rootUri":url::Url::from_directory_path(&fixture.root).unwrap().to_string()
        }),
    );
    for (notification, root) in [
        ("notifications/initialized", &b),
        ("notifications/roots/list_changed", &fixture.root),
    ] {
        let message = json!({"jsonrpc":"2.0","method":notification});
        server.send(format!("{message}\n").as_bytes());
        let query = server.response();
        assert_eq!(query["method"], "roots/list");
        let response = json!({"jsonrpc":"2.0","id":query["id"],
            "result":{"roots":[{"uri":url::Url::from_directory_path(root).unwrap().to_string()}]}});
        server.send(format!("{response}\n").as_bytes());
        assert_eq!(
            server.rooted("keel_rules_list", json!({}))["root"],
            root_text(root)
        );
    }
    server.finish();
}

#[test]
fn linked_memory_results_round_trip_through_mcp_show() {
    let fixture = Fixture::new();
    let peer = fixture.root.parent().unwrap().join("memory-peer");
    let notes = fixture.root.parent().unwrap().join("peer-notes");
    put(&fixture.root.join(".keel/config.yaml"), "version: 1\n");
    put(&peer.join(".keel/config.yaml"), "memory: {sources: [../peer-notes]}\n");
    put(&peer.join(".keel/rules/topic.md"), "linkedneedle rule body");
    put(&notes.join("topic.md"), "linkedneedle custom body");
    let mut server = fixture.start();
    for source in ["keel", "custom"] {
        let hits = server.data("keel_mem_search", json!({"query":"linkedneedle","source":source,"repos":[peer]}));
        assert_eq!(hits.as_array().unwrap().len(), 1);
        let hit = &hits[0];
        assert_eq!(hit["root"], root_text(&peer));
        let shown = server.rooted("keel_mem_show", json!({"sessionId":hit["sessionId"],"root":hit["root"]}));
        assert_eq!(shown["summary"]["id"], hit["sessionId"]);
        let sessions = server.data("keel_mem_sessions", json!({"source":source,"repos":[peer]}));
        assert_eq!(sessions[0]["root"], hit["root"]);
        let shown = server.rooted("keel_mem_show", json!({"sessionId":sessions[0]["id"],"root":sessions[0]["root"]}));
        assert_eq!(shown["summary"]["id"], sessions[0]["id"]);
    }
    server.finish();
    let mut locked = fixture.launch(&fixture.home, true, true);
    assert!(locked.text("keel_mem_search", json!({"query":"linkedneedle","repos":[peer]}), true).contains("locked root"));
    locked.finish();
}

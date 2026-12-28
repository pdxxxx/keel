use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
};

#[cfg(windows)]
use dunce::canonicalize;
#[cfg(not(windows))]
use std::fs::canonicalize;

fn server(home: &Path, repo: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
    command
        .current_dir(home)
        .args(["desktop", "serve", "--repo"])
        .arg(repo)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("appdata"))
        .env("LOCALAPPDATA", home.join("local"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("KEEL_CEILING_DIRS", home.parent().unwrap())
        .env_remove("KEEL_CONTEXT_CONFIG")
        .env_remove("KEEL_CONTEXT_URL")
        .env_remove("KEEL_CONTEXT_KEY");
    command
}

fn packet(id: usize, tool: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":args}})
}

#[test]
fn desktop_is_pinned_ignores_guest_roots_and_does_not_watch_on_connect() {
    let temp = tempfile::tempdir().unwrap();
    let base = canonicalize(temp.path()).unwrap();
    let home = base.join("home");
    let repo = base.join("host repo 文");
    let other = base.join("other");
    fs::create_dir_all(home.join(".keel")).unwrap();
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(other.join(".git")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let uri = url::Url::from_directory_path(&other).unwrap().to_string();
    let frames = [
        json!({"id":1,"method":"initialize","jsonrpc":"2.0","params":{
            "protocolVersion":"2025-06-18","clientInfo":{"name":"Claude Desktop","version":"test"},
            "capabilities":{"roots":{"listChanged":true}},"rootUri":uri,"workspaceFolders":[{"uri":uri}]
        }}),
        json!({"method":"notifications/initialized","jsonrpc":"2.0"}),
        json!({"id":2,"method":"tools/list","jsonrpc":"2.0"}),
        packet(
            3,
            "keel_context",
            json!({"sessionLimit":0,"hotspotLimit":0}),
        ),
        packet(4, "keel_rules_list", json!({"root":"."})),
        packet(
            5,
            "keel_task_create",
            json!({"root":other,"title":"must not write"}),
        ),
        packet(
            6,
            "keel_context",
            json!({"root":"/sessions/guest/mnt/host repo 文"}),
        ),
        packet(7, "keel_mem_sessions", json!({"scope":"all"})),
        packet(8, "keel_context", json!({"root":"../other"})),
    ];
    let mut process = server(&home, &repo)
        .env(
            "KEEL_CONTEXT_URL",
            format!("http://{}", listener.local_addr().unwrap()),
        )
        .env("KEEL_CONTEXT_KEY", "synthetic-only")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    for frame in frames {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let result = process.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let replies: Vec<Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 8);
    let response = |id: usize| &replies.iter().find(|row| row["id"] == id).unwrap()["result"];
    assert_eq!(
        response(1)["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(
        response(1)["instructions"]
            .as_str()
            .unwrap()
            .contains("Cowork")
    );
    let tools = response(2)["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 17);
    assert!(tools.iter().all(|tool| {
        tool["inputSchema"]["properties"]["root"]["description"]
            .as_str()
            .unwrap()
            .contains("Omit")
    }));
    let context: Value =
        serde_json::from_str(response(3)["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(context["root"], repo.to_str().unwrap().replace('\\', "/"));
    assert_eq!(context["rootFallback"], false);
    assert_ne!(response(4)["isError"], true);
    for id in 5..=8 {
        assert_eq!(response(id)["isError"], true, "{id}: {}", response(id));
    }
    assert!(!other.join(".keel").exists());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn desktop_serve_requires_the_exact_marked_host_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = canonicalize(temp.path()).unwrap();
    let home = base.join("home");
    let project = base.join("repo");
    let nested = project.join("nested");
    fs::create_dir_all(home.join(".git")).unwrap();
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::create_dir_all(nested.join(".keel")).unwrap();
    for path in [&home, &nested, &base, Path::new("../repo"), Path::new(".")] {
        let result = server(&home, path).output().unwrap();
        assert!(!result.status.success(), "{path:?}");
        assert!(result.stdout.is_empty());
    }
}

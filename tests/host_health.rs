use serde_json::{Value, json};
use std::{fs, net::TcpListener, path::Path, process::Command};

fn command(home: &Path, project: &Path) -> Command {
    let mut process = Command::new(env!("CARGO_BIN_EXE_keel"));
    process
        .current_dir(project)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LOCALAPPDATA", home.join("state"))
        .env("APPDATA", home.join("app"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("KEEL_CEILING_DIRS", home.parent().unwrap())
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("KEEL_CONTEXT_CONFIG")
        .env_remove("KEEL_CONTEXT_URL")
        .env_remove("KEEL_CONTEXT_KEY")
        .env_remove("KEEL_COMPACT_AUTO_SYNC")
        .env_remove("KEEL_COMPACT_STORAGE");
    process
}

#[test]
fn explicit_three_host_repair_preflights_before_writes_and_never_grants_trust() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let base = dunce::canonicalize(temp.path()).unwrap();
    #[cfg(not(windows))]
    let base = fs::canonicalize(temp.path()).unwrap();
    let home = base.join("user");
    let repo = base.join("work");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(home.join(".gemini/config")).unwrap();
    let ag = home.join(".gemini/config/hooks.json");
    let codex = home.join(".codex/hooks.json");
    let claude = home.join(".claude/settings.json");
    let run = |action: &str, dry: bool| {
        let mut process = command(&home, &repo);
        process.args([
            "hook",
            action,
            "--host",
            "codex,claude,antigravity",
            "--global",
            "--compact",
            "--with-reminder",
            "--json",
        ]);
        if dry {
            process.arg("--dry-run");
        }
        process.output().unwrap()
    };
    fs::write(&ag, "not-json").unwrap();
    assert!(!run("install", false).status.success());
    assert!(!codex.exists() && !claude.exists());
    let foreign = json!({"user-owned":{"Stop":[{"type":"command","command":"other"}]}});
    fs::write(&ag, foreign.to_string()).unwrap();
    assert!(run("install", true).status.success());
    assert!(!codex.exists() && !claude.exists());
    assert_eq!(fs::read_to_string(&ag).unwrap(), foreign.to_string());
    let first = run("install", false);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let files = [&codex, &claude, &ag];
    let before = files.map(|path| fs::read(path).unwrap());
    assert!(run("install", false).status.success());
    assert_eq!(files.map(|path| fs::read(path).unwrap()), before);
    assert!(!home.join(".codex/config.toml").exists());
    let result = command(&home, &repo)
        .args(["doctor", "--global", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["clientVersion"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["autoSyncEnabled"], false);
    assert_eq!(report["hosts"][0]["trust"]["compact"], "not-recorded");
    let hosts = report["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 4);
    let desktop = &hosts[3];
    assert_eq!(desktop["host"], "claude-desktop");
    assert_eq!(desktop["surfaces"]["code"]["compact"], hosts[1]["compact"]);
    assert_eq!(desktop["surfaces"]["chat"]["shellHooks"], false);
    assert_eq!(desktop["surfaces"]["cowork"]["cloudUsesLocalMcp"], false);
    assert_eq!(desktop["mcp"]["configExists"], false);
    for host in &hosts[..3] {
        assert_eq!(host["compact"]["installed"], true, "{host}");
        assert_eq!(host["reminder"]["installed"], true, "{host}");
    }
    assert!(run("uninstall", false).status.success());
    assert!(!codex.exists() && !claude.exists());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&ag).unwrap()).unwrap(),
        foreign
    );
}

#[test]
fn global_doctor_never_follows_arbitrary_endpoints_or_exposes_user_configuration() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let base = dunce::canonicalize(temp.path()).unwrap();
    #[cfg(not(windows))]
    let base = fs::canonicalize(temp.path()).unwrap();
    let home = base.join("user");
    let root = base.join("work");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(home.join(".codex")).unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let endpoint = format!(
        "http://{}/mcp/magpie/hub/codex?secret=PRIVATE",
        server.local_addr().unwrap()
    );
    fs::write(
        home.join(".codex/config.toml"),
        format!("[mcp_servers.magpie]\nurl='{endpoint}'\n"),
    )
    .unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"mcpServers":{"keel":{"command":"PRIVATE","disabled":true}}}"#,
    )
    .unwrap();
    let result = command(&home, &root)
        .args(["doctor", "--global", "--probe", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(!String::from_utf8_lossy(&result.stdout).contains("PRIVATE"));
    assert!(result.stderr.is_empty());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["hosts"][0]["mcp"]["probe"],
        "no-supported-loopback-route"
    );
    assert_eq!(report["hosts"][1]["mcp"]["direct"], false);
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

#[path = "support/link.rs"]
mod link;
use link::link_dir;

const BIN: &str = env!("CARGO_BIN_EXE_keel");

struct Repo {
    temp: TempDir,
    root: PathBuf,
    home: PathBuf,
    state: PathBuf,
}
impl Repo {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        // Transcript fixtures model hosts reporting canonical workspace paths.
        // Hosted Windows uses an 8.3 spelling for TEMP; macOS may use /var.
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let root = base.join("repo 文");
        let home = base.join("home");
        let state = base.join("state");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&root).unwrap();
        Self {
            temp,
            root,
            home,
            state,
        }
    }
    fn with_git() -> Self {
        let repo = Self::new();
        git(&repo.root, &["init", "--quiet"]);
        repo
    }
    fn command(&self) -> Command {
        self.command_for(Path::new(BIN))
    }
    fn command_for(&self, binary: &Path) -> Command {
        let mut command = self.unrooted_command(binary);
        command.arg("-C").arg(&self.root).arg("--json");
        command
    }
    fn unrooted_command(&self, binary: &Path) -> Command {
        let mut command = Command::new(binary);
        command
            .current_dir(&self.home)
            .env("USERPROFILE", &self.home)
            .env("HOME", &self.home)
            .env("APPDATA", self.home.join("appdata"))
            .env("LOCALAPPDATA", self.home.join("cache"))
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env("KEEL_CEILING_DIRS", self.temp.path())
            .env_remove("KEEL_MEM_DIRS")
            .env_remove("KEEL_MEM_EXCLUDE_SESSION")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_SESSION_ID")
            .env_remove("CODEX_THREAD_ID");
        command
    }
    fn exec(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> Value {
        let out = self.exec(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.stderr.is_empty());
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(response["root"].is_string(), "{args:?}: root missing");
        if matches!(
            args,
            ["rules", "list", ..]
                | ["task", "list", ..]
                | ["mem", "sources" | "sessions" | "search", ..]
                | ["hotspots", ..]
        ) && response["items"].is_array()
        {
            response["items"].clone()
        } else {
            response
        }
    }
    fn fail(&self, args: &[&str]) -> Output {
        let out = self.exec(args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.starts_with("keel: ") && err.lines().count() == 1,
            "{err}"
        );
        out
    }
    fn st(&self) -> &str {
        self.state.to_str().unwrap()
    }
    fn put(&self, name: &str, contents: impl AsRef<[u8]>) {
        put(&self.root.join(name), contents);
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.root.join(name)).unwrap()
    }
}
fn put(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

const ANTIGRAVITY_PROJECT: &str = ".agents/hooks.json";
const ANTIGRAVITY_GLOBAL: &str = ".gemini/config/hooks.json";
const HOSTS: [(&str, &str, &str); 5] = [
    ("claude", ".claude/settings.json", "UserPromptSubmit"),
    ("codex", ".codex/hooks.json", "UserPromptSubmit"),
    ("gemini", ".gemini/settings.json", "BeforeAgent"),
    ("cursor", ".cursor/hooks.json", "sessionStart"),
    ("antigravity", ANTIGRAVITY_PROJECT, "SessionStart"),
];

#[test]
fn hook_lifecycle_preserves_user_settings_and_reports_session_granularity() {
    let repo = Repo::with_git();
    repo.ok(&["init"]);
    repo.ok(&["update"]);
    let preview = repo.ok(&["hook", "install", "--target", "all", "--dry-run"]);
    assert_eq!(preview["created"].as_array().unwrap().len(), HOSTS.len());
    let status = repo.ok(&["hook", "status"]);
    assert_eq!(status["targets"].as_array().unwrap().len(), HOSTS.len());
    for (n, (host, file, event)) in HOSTS.into_iter().enumerate() {
        assert!(!repo.root.join(file).exists());
        assert_eq!(status["targets"][n]["installed"], false);
        let user = if host == "cursor" {
            json!({"command":"mine"})
        } else {
            json!({"matcher":"custom","hooks":[{"type":"command","command":"mine"}]})
        };
        let mut original =
            json!({"color":"blue","hooks":{event:[user],"Stop":[{"command":"keep"}]}});
        if host == "cursor" {
            original["version"] = json!(1);
        } else if host == "antigravity" {
            original = json!({"orca":{"SessionStart":[{"type":"command","command":"orca start"}]}});
        }
        repo.put(file, original.to_string());
        let dry = repo.ok(&["hook", "install", "--target", host, "--dry-run"]);
        assert_eq!(dry["updated"], json!([file]));
        assert_eq!(repo.read(file), original.to_string().as_bytes());
        let install = repo.ok(&["hook", "install", "--target", host]);
        assert_eq!(install["updated"], json!([file]));
        let bytes = repo.read(file);
        let config: Value = serde_json::from_slice(&bytes).unwrap();
        let command = format!("keel hook emit --host {host}");
        if host == "antigravity" {
            assert_eq!(config["orca"], original["orca"]);
            assert_eq!(
                config["keel-reminder"],
                json!({"SessionStart":[{"type":"command","command":command}]})
            );
            assert!(config.get("hooks").is_none());
        } else {
            let groups = config["hooks"][event].as_array().unwrap();
            assert_eq!(groups.len(), 2);
            assert_eq!(groups[0], user);
            if host == "cursor" {
                assert_eq!(config["version"], 1);
                assert_eq!(groups[1], json!({"command":command}));
            } else {
                assert_eq!(
                    groups[1]["matcher"],
                    if host == "gemini" { "*" } else { "" }
                );
                assert_eq!(groups[1]["hooks"][0]["type"], "command");
                assert_eq!(groups[1]["hooks"][0]["command"], command);
            }
        }
        if matches!(host, "cursor" | "antigravity") {
            assert_eq!(install["targets"][0]["granularity"], "session-start");
            assert!(
                install["targets"][0]["scopeNote"]
                    .as_str()
                    .unwrap()
                    .contains("session start")
            );
        }
        let status = repo.ok(&["hook", "status", "--target", host]);
        assert_eq!(status["targets"], install["targets"]);
        assert_eq!(status["targets"][0]["installed"], true);
        assert_eq!(status["targets"][0]["command"], command);
        assert!(
            status["targets"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with(file)
        );
        assert_eq!(
            repo.ok(&["hook", "install", "--target", host])["skipped"],
            json!([file])
        );
        repo.ok(&["hook", "uninstall", "--target", host, "--dry-run"]);
        assert_eq!(repo.read(file), bytes);
        repo.ok(&["hook", "uninstall", "--target", host]);
        assert_eq!(
            serde_json::from_slice::<Value>(&repo.read(file)).unwrap(),
            original
        );
        assert_eq!(
            repo.ok(&["hook", "uninstall", "--target", host])["skipped"],
            json!([file])
        );
    }
}

#[test]
fn only_explicit_global_hook_edits_can_write_home() {
    let repo = Repo::new();
    repo.put(".keel/tasks/.gitkeep", "");
    for action in ["install", "uninstall"] {
        repo.fail(&["hook", action, "--target", "all"]);
    }
    let install = repo.ok(&["hook", "install", "--target", "all", "--global"]);
    assert_eq!(install["created"].as_array().unwrap().len(), HOSTS.len());
    let status = repo.ok(&["hook", "status", "--global"]);
    for (index, (host, file, _)) in HOSTS.into_iter().enumerate() {
        let global = if host == "antigravity" {
            ANTIGRAVITY_GLOBAL
        } else {
            file
        };
        assert!(repo.home.join(global).is_file());
        assert!(!repo.root.join(file).exists());
        let row = &status["targets"][index];
        assert_eq!(row["installed"], true);
        assert!(row["path"].as_str().unwrap().ends_with(global));
    }
    assert!(!repo.home.join(ANTIGRAVITY_PROJECT).exists());
    assert_eq!(
        repo.ok(&["hook", "status"])["targets"][0]["installed"],
        false
    );
    let removed = repo.ok(&["hook", "uninstall", "--target", "all", "--global"]);
    assert_eq!(removed["removed"], install["created"]);
    assert!(!repo.home.join(ANTIGRAVITY_GLOBAL).exists());
    assert!(
        HOSTS
            .iter()
            .all(|(_, file, _)| !repo.home.join(file).exists())
    );
}

#[test]
fn antigravity_alias_installs_independent_native_hooks_and_respects_disabled_entries() {
    let repo = Repo::with_git();
    let path = repo.home.join(ANTIGRAVITY_GLOBAL);
    let original =
        json!({"orca":{"enabled":true,"SessionStart":[{"type":"command","command":"orca"}]}});
    put(&path, original.to_string());
    let run = |action: &str, compact: bool| {
        let mut args = vec!["hook", action, "--host", "agy", "--global"];
        if compact {
            args.push("--compact");
        }
        repo.ok(&args)
    };
    let reminder = run("install", false);
    assert_eq!(reminder["targets"][0]["host"], "antigravity");
    assert_eq!(reminder["targets"][0]["event"], "SessionStart");
    let compact = run("install", true);
    assert_eq!(compact["targets"][0]["event"], "PreToolUse");
    assert_eq!(run("install", true)["skipped"], json!([ANTIGRAVITY_GLOBAL]));
    let mut settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(settings["orca"], original["orca"]);
    assert_eq!(
        settings["keel-compact"],
        json!({"PreToolUse":[{"matcher":"run_command","hooks":[{
            "type":"command","command":"keel hook emit --host antigravity --compact"
        }]}]})
    );
    for (key, compact) in [("keel-reminder", false), ("keel-compact", true)] {
        assert_eq!(run("status", compact)["targets"][0]["installed"], true);
        settings[key]["enabled"] = json!(false);
        let disabled = settings.to_string();
        put(&path, &disabled);
        assert_eq!(run("status", compact)["targets"][0]["installed"], false);
        let mut args = vec!["hook", "install", "--host", "antigravity", "--global"];
        if compact {
            args.push("--compact");
        }
        repo.fail(&args);
        assert_eq!(fs::read(&path).unwrap(), disabled.as_bytes());
    }
    put(&path, original.to_string());
    run("install", true);
    run("install", false);
    run("uninstall", false);
    assert_eq!(run("status", true)["targets"][0]["installed"], true);
    run("uninstall", true);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        original
    );
    assert!(!repo.root.join(ANTIGRAVITY_PROJECT).exists());
}

#[test]
fn antigravity_project_cleanup_and_force_restore_cannot_edit_aliased_global_settings() {
    for link_before_ablation in [true, false] {
        let repo = Repo::with_git();
        repo.ok(&["init"]);
        repo.put(
            ANTIGRAVITY_PROJECT,
            r#"{"orca":{"Stop":[{"type":"command","command":"trellis old"}]}}"#,
        );
        repo.ok(&["hook", "install", "--host", "agy"]);
        let link = || {
            fs::create_dir_all(repo.home.join(".gemini")).unwrap();
            link_dir(
                &repo.home.join(".gemini/config"),
                &repo.root.join(".agents"),
            );
        };
        let original = repo.read(ANTIGRAVITY_PROJECT);
        if link_before_ablation {
            link();
            repo.fail(&["hook", "uninstall", "--host", "agy"]);
            assert_eq!(repo.ok(&["migrate", "plan"])["conflicts"], json!([]));
        }
        repo.ok(&["ablate", "--state-dir", repo.st()]);
        let after = repo.read(ANTIGRAVITY_PROJECT);
        if link_before_ablation {
            assert_eq!(after, original);
        } else {
            assert_ne!(after, original);
            link();
            repo.fail(&["restore", "--force", "--state-dir", repo.st()]);
            assert!(!repo.root.join(".keel/config.yaml").exists());
        }
        assert_eq!(fs::read(repo.home.join(ANTIGRAVITY_GLOBAL)).unwrap(), after);
    }
}

fn emit(repo: &Repo, host: &str, payload: &str) -> Value {
    emit_with(repo.command(), host, payload)
}

fn emit_with(mut command: Command, host: &str, payload: &str) -> Value {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = command
        .args(["hook", "emit", "--host", host])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{:?}", out.stderr);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

const LOCAL_HOOK_REMINDER: &str = "Lead with your judgment in the user's language. Skip pleasantries and templates. Flag faulty premises. When unclear, check code and Keel context first, then ask only about unresolved choices with recommended defaults. Sketch complex flows, architecture or tradeoffs (terminal ASCII, document Mermaid). State actual checks, results, gaps and risks.";
const REMOTE_HOOK_REMINDER: &str = "Remote search enabled. For intent, cross-file or unfamiliar code, call keel_code_search (query, absolute root) before rg/grep/glob or bulk reads. Always search during indexing; use hits now, never wait for ready. No MCP? Use keel -C <repo> code search \"<query>\". Known symbol: lexical: true + noSync: true (--lexical --no-sync, still remote). Reserve rg for literals, regex, config, follow-up inspection or gaps when search is unavailable, disallowed or incomplete.";

fn expected_hook(host: &str, event: &str, text: &str) -> Value {
    match host {
        "cursor" => json!({"additional_context":text}),
        "antigravity" => json!({"injectSteps":[{"systemMessage":{"systemMessage":text}}]}),
        _ => json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":text}}),
    }
}

#[test]
fn pure_local_hook_output_keeps_its_exact_bytes() {
    let repo = Repo::new();
    for marked in [false, true] {
        if marked { repo.put(".keel/config.yaml", "hooks: {repoSignals: false}\n"); }
        for (host, _, event) in HOSTS {
            let output = repo.command().args(["hook", "emit", "--host", host]).output().unwrap();
            assert_eq!(output.status.code(), Some(0));
            assert!(output.stderr.is_empty());
            let expected = format!("{}\n", expected_hook(host, event, LOCAL_HOOK_REMINDER));
            assert_eq!(output.stdout, expected.as_bytes());
            assert!(!expected.contains("keel_code_search"));
        }
    }
}

#[test]
fn enabled_remote_hook_guidance_uses_local_user_and_environment_configuration() {
    let remote = "context: {url: 'https://example.invalid', key: fixture-private-key, enabled: true}\n";
    let text = format!("{LOCAL_HOOK_REMINDER}\n{REMOTE_HOOK_REMINDER}");
    for layer in ["local", "user", "custom", "env"] {
        for marked in [false, true] {
            if layer == "local" && !marked { continue; }
            let repo = Repo::new();
            if marked { repo.put(".keel/config.yaml", "hooks: {repoSignals: false}\n"); }
            let custom = repo.home.join("context-custom.yaml");
            match layer {
                "local" => repo.put(".keel/config.local.yaml", remote),
                "user" => {
                    put(&repo.home.join(".config/keel/context.yaml"), remote);
                    put(&repo.home.join("appdata/keel/context.yaml"), remote);
                }
                "custom" => put(&custom, remote),
                _ => (),
            }
            for (host, _, event) in HOSTS {
                let mut command = if marked { repo.command() } else { repo.unrooted_command(Path::new(BIN)) };
                if layer == "env" { command.env("KEEL_CONTEXT_URL", "https://example.invalid").env("KEEL_CONTEXT_KEY", "fixture-private-key"); }
                if layer == "custom" { command.env("KEEL_CONTEXT_CONFIG", &custom); }
                let actual = emit_with(command, host, "{}");
                assert_eq!(actual, expected_hook(host, event, &text), "{layer}, marked={marked}");
                assert!(!actual.to_string().contains("fixture-private-key"));
                assert!(!actual.to_string().contains("example.invalid"));
            }
        }
    }
}

#[test]
fn disabled_or_invalid_remote_configuration_preserves_local_hook_bytes() {
    for remote in [
        "context: {url: 'https://example.invalid', key: fixture-private-key, enabled: false}",
        "context: {url: 'https://example.invalid'}",
        "context: {url: invalid-url, key: fixture-private-key}",
        "context: {enabled: invalid}",
        "context: [",
    ] {
        for marked in [false, true] {
            let repo = Repo::new();
            if marked {
                repo.put(".keel/config.yaml", "hooks: {repoSignals: false}\n");
                repo.put(".keel/config.local.yaml", remote);
            } else {
                put(&repo.home.join(".config/keel/context.yaml"), remote);
                put(&repo.home.join("appdata/keel/context.yaml"), remote);
            }
            for (host, _, event) in HOSTS {
                let output = repo.command().args(["hook", "emit", "--host", host]).output().unwrap();
                assert_eq!(output.status.code(), Some(0));
                assert!(output.stderr.is_empty());
                assert_eq!(output.stdout, format!("{}\n", expected_hook(host, event, LOCAL_HOOK_REMINDER)).as_bytes());
            }
        }
    }
}

#[test]
fn reminder_opt_out_preserves_signals_without_either_reminder() {
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "hooks: {reminder: false, gitTimeoutMs: 0}\n");
    repo.put(".keel/config.local.yaml", "context: {url: 'https://example.invalid', key: fixture-private-key}\n");
    repo.put(".keel/tasks/decision/meta.json", r#"{"id":"decision","title":"Decision","status":"open"}"#);
    repo.put(".keel/tasks/decision/spec.md", "## Open Questions\n- [ ] Pending choice\n");
    for (host, _, event) in HOSTS {
        assert_eq!(emit(&repo, host, "{}"), expected_hook(host, event, "Unresolved questions in open tasks: decision (1)."));
    }
    repo.put(".keel/config.yaml", "hooks: {reminder: false, repoSignals: false}\n");
    for (host, _, _) in HOSTS { assert_eq!(emit(&repo, host, "{}"), json!({})); }
}

#[test]
fn remote_hook_uses_effective_payload_root_without_writes_or_network() {
    use std::collections::BTreeMap;
    use std::net::TcpListener;
    let repo = Repo::new();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    repo.put(".keel/config.yaml", "hooks: {repoSignals: false}\n");
    repo.put(".keel/config.local.yaml", format!("context: {{url: 'http://{}', key: fixture-private-key, timeoutMs: 1, watch: true}}\n", listener.local_addr().unwrap()));
    let disabled = repo.root.join("disabled");
    put(&disabled.join(".keel/config.yaml"), "hooks: {repoSignals: false}\n");
    put(&disabled.join(".keel/config.local.yaml"), "context: {enabled: false}\n");
    let snapshot = || {
        walkdir::WalkDir::new(repo.temp.path()).into_iter().map(|entry| {
            let entry = entry.unwrap();
            let content = entry.file_type().is_file().then(|| fs::read(entry.path()).unwrap());
            (entry.path().to_owned(), content)
        }).collect::<BTreeMap<_, _>>()
    };
    let before = snapshot();
    for (host, _, event) in HOSTS {
        let enabled = emit_with(repo.unrooted_command(Path::new(BIN)), host, &json!({"cwd":repo.root}).to_string());
        assert_eq!(enabled, expected_hook(host, event, &format!("{LOCAL_HOOK_REMINDER}\n{REMOTE_HOOK_REMINDER}")));
        assert_eq!(emit(&repo, host, &json!({"cwd":disabled}).to_string()), expected_hook(host, event, LOCAL_HOOK_REMINDER));
        let mut command = repo.unrooted_command(Path::new(BIN));
        command.env("KEEL_CONTEXT_URL", format!("http://{}", listener.local_addr().unwrap())).env("KEEL_CONTEXT_KEY", "fixture-private-key");
        assert_eq!(emit_with(command, host, "{}"), enabled);
    }
    assert_eq!(snapshot(), before);
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn cursor_hook_uses_the_first_nonempty_workspace_root_unless_cwd_is_set() {
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "hooks: {repoSignals: false}");
    repo.put(
        ".keel/config.local.yaml",
        "hooks: {reminder: false, repoSignals: true, gitTimeoutMs: 0}",
    );
    let task = repo.ok(&["task", "create", "pick-format"]);
    repo.put(
        task["specFile"].as_str().unwrap(),
        "## Open Questions\n- [ ] Which format?\n",
    );
    let other = repo.temp.path().join("other");
    put(
        &other.join(".keel/config.yaml"),
        "hooks: {reminder: false, repoSignals: false}",
    );
    // A global registration runs outside the project with no CLI root override.
    let run = |payload: Value| {
        emit_with(
            repo.unrooted_command(Path::new(BIN)),
            "cursor",
            &payload.to_string(),
        )
    };
    let expected = json!({"additional_context":format!(
        "Unresolved questions in open tasks: {} (1).",task["id"].as_str().unwrap()
    )});
    assert_eq!(run(json!({"workspace_roots":[repo.root]})), expected);
    assert_eq!(
        run(json!({"cwd":"","workspace_roots":["",repo.root,other]})),
        expected
    );
    assert_eq!(
        run(json!({"cwd":other,"workspace_roots":[repo.root]})),
        json!({})
    );
}

#[test]
fn antigravity_session_start_uses_cwd_before_workspace_paths() {
    let repo = Repo::new();
    repo.put(
        ".keel/config.yaml",
        "hooks: {reminder: false, repoSignals: false}",
    );
    let other = repo.temp.path().join("other");
    put(
        &other.join(".keel/config.yaml"),
        "hooks: {repoSignals: false}",
    );
    let run = |payload: Value| {
        emit_with(
            repo.unrooted_command(Path::new(BIN)),
            "agy",
            &payload.to_string(),
        )
    };
    assert_eq!(
        run(json!({"cwd":"","workspacePaths":["",repo.root,other]})),
        json!({})
    );
    assert_eq!(
        run(json!({"cwd":other,"workspacePaths":[repo.root]})),
        expected_hook("antigravity", "SessionStart", LOCAL_HOOK_REMINDER)
    );
}

#[test]
fn hook_empty_context_is_a_noop_for_every_host() {
    let repo = Repo::new();
    for config in [
        "hooks: {reminder: false, repoSignals: false}",
        "hooks: {reminder: false}",
    ] {
        repo.put(".keel/config.yaml", config);
        for (host, _, _) in HOSTS {
            assert_eq!(emit(&repo, host, "{}"), json!({}), "{host} with {config}");
        }
    }
}

#[test]
fn hook_questions_show_the_two_newest_ids_and_count_other_pending_tasks() {
    let repo = Repo::new();
    repo.put(
        ".keel/config.yaml",
        "hooks: {reminder: false, gitTimeoutMs: 0}",
    );
    // Imported specs may lack timestamps. Closed and resolved tasks never contribute to overflow.
    for (id, status, count) in [
        ("2026-12-16-old", "open", 3),
        ("2026-12-18-latest", "open", 1),
        ("2026-12-17-mid", "open", 2),
        ("2026-12-19-closed", "done", 1),
        ("2026-12-20-settled", "open", 0),
    ] {
        let dir = format!(".keel/tasks/{id}");
        repo.put(
            &format!("{dir}/meta.json"),
            json!({"id":id,"title":id,"status":status}).to_string(),
        );
        repo.put(
            &format!("{dir}/spec.md"),
            format!(
                "## Open Questions\n- [x] settled\n{}",
                "- [ ] pending\n".repeat(count)
            ),
        );
    }
    assert_eq!(
        emit(&repo, "cursor", "{}"),
        json!({
            "additional_context":"Unresolved questions in open tasks: 2026-12-18-latest (1), 2026-12-17-mid (2) +1 more."
        })
    );
}

#[test]
fn hook_payloads_are_native_and_fail_open_outside_keel() {
    let repo = Repo::with_git();
    let sentinel = repo.temp.path().join("git-trace");
    let plain = repo
        .command()
        .args(["hook", "emit", "--host", "cursor"])
        .env("GIT_TRACE", &sentinel)
        .output()
        .unwrap();
    assert!(plain.status.success() && !sentinel.exists());
    let text =
        serde_json::from_slice::<Value>(&plain.stdout).unwrap()["additional_context"].clone();
    assert!(text.as_str().unwrap().contains("Mermaid"));
    for (host, _, event) in HOSTS {
        let expected = expected_hook(host, event, text.as_str().unwrap());
        assert_eq!(emit(&repo, host, "not json"), expected);
    }
    repo.put(".keel/config.yaml", "version: 1");
    let marked = repo
        .command()
        .args(["hook", "emit", "--host", "cursor"])
        .env("GIT_TRACE", &sentinel)
        .output()
        .unwrap();
    assert!(marked.status.success() && sentinel.is_file());
    repo.put(".keel/config.yaml", "hooks: [");
    assert_eq!(emit(&repo, "cursor", "{}")["additional_context"], text);
    repo.put(
        ".keel/config.yaml",
        "hooks: {reminder: false, repoSignals: false}",
    );
    assert_eq!(emit(&repo, "cursor", "bad input"), json!({}));
    put(
        &repo.home.join(".keel/config.yaml"),
        "hooks: {reminder: false}",
    );
    let other = json!({"cwd":repo.home}).to_string();
    assert_eq!(emit(&repo, "cursor", &other)["additional_context"], text);
    let missing = json!({"cwd":repo.root.join("missing")}).to_string();
    assert_eq!(emit(&repo, "cursor", &missing)["additional_context"], text);
}

#[test]
fn hook_signals_use_only_open_questions_and_active_matching_invariants() {
    let repo = Repo::with_git();
    repo.ok(&["init"]);
    repo.put(
        ".keel/config.yaml",
        "hooks: {reminder: false, gitTimeoutMs: 30000}",
    );
    repo.put("src/中文 file.rs", "changed");
    for (name, severity, glob) in [
        ("risk", "invariant", "src/**"),
        ("advice", "guideline", "src/**"),
        ("unrelated", "invariant", "web/**"),
    ] {
        repo.put(
            &format!(".keel/rules/{name}.md"),
            format!(
                "---\nid: {name}\nsummary: Check\nseverity: {severity}\npaths: ['{glob}']\n---\n"
            ),
        );
    }
    for (slug, done) in [("decide", false), ("closed", true), ("settled", false)] {
        let created = repo.ok(&["task", "create", slug]);
        let spec = if slug == "settled" {
            "## Open Questions\n- [x] done"
        } else {
            "## 待决问题\n- [ ] private\n- [X] resolved\n- [ ] second\n"
        };
        repo.put(created["specFile"].as_str().unwrap(), spec);
        if done {
            repo.ok(&["task", "done", created["id"].as_str().unwrap()]);
        }
    }
    let context = || {
        emit(&repo, "cursor", "not JSON")["additional_context"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let text = context();
    assert!(
        text.contains("decide (2)") && text.contains("risk"),
        "{text}"
    );
    for excluded in [
        "private",
        "closed",
        "settled",
        "advice",
        "unrelated",
        "Mermaid",
    ] {
        assert!(!text.contains(excluded), "{text}");
    }
    for n in 0..6 {
        repo.put(
            &format!(".keel/rules/high-{n}.md"),
            format!(
                "---\nid: high-{n}\nsummary: Limit\nseverity: invariant\npaths: ['src/**']\n---\n"
            ),
        );
    }
    let text = context();
    assert!(
        text.contains("high-4") && !text.contains("high-5") && text.contains("+2 more"),
        "{text}"
    );
    // An unavailable Git executable must not suppress the task signal.
    let output = repo
        .command()
        .env("PATH", &repo.home)
        .args(["hook", "emit", "--host", "cursor"])
        .output()
        .unwrap();
    assert!(output.status.success() && output.stderr.is_empty());
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = data["additional_context"].as_str().unwrap();
    assert!(
        text.contains("decide (2)") && !text.contains("invariants"),
        "{text}"
    );
    repo.put(".keel/config.local.yaml", "hooks: {gitTimeoutMs: 0}");
    let text = context();
    assert!(text.contains("decide") && !text.contains("risk"));
    repo.put(".keel/config.local.yaml", "hooks: {repoSignals: false}");
    assert_eq!(emit(&repo, "cursor", "not JSON"), json!({}));
    repo.put(
        ".keel/config.local.yaml",
        "hooks: {reminder: true, repoSignals: false}",
    );
    let text = context();
    assert!(text.contains("Mermaid") && !text.contains("decide"));
}

#[test]
fn doctor_warns_on_unrelated_invalid_hook_json_but_writes_still_refuse_it() {
    let repo = Repo::with_git();
    repo.ok(&["init"]);
    let file = ".cursor/hooks.json";
    let jsonc = "{\n// personal settings\n\"version\": 1\n}";
    repo.put(file, jsonc);
    let report = repo.ok(&["doctor"]);
    assert_eq!(report["errors"], json!([]));
    let warnings = report["warnings"].to_string();
    assert!(
        warnings.contains(file) && warnings.contains("JSON"),
        "{warnings}"
    );
    for action in ["install", "uninstall"] {
        let out = repo.fail(&["hook", action, "--target", "all"]);
        assert!(String::from_utf8_lossy(&out.stderr).contains("Invalid JSON"));
        assert!(!repo.root.join(".claude/settings.json").exists());
    }
    let out = repo.fail(&["ablate", "--state-dir", repo.st()]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Invalid JSON"));
    assert!(repo.root.join(".keel/config.yaml").is_file());
    assert_eq!(repo.read(file), jsonc.as_bytes());
}

#[test]
fn doctor_reports_bad_keel_json_and_wrong_host_without_partially_installing() {
    let repo = Repo::new();
    repo.ok(&["init"]);
    assert!(repo.ok(&["doctor"]).get("hooks").is_none());
    let broken = r#"{"command":"keel hook emit --host cursor""#;
    repo.put(".cursor/hooks.json", broken);
    repo.fail(&["hook", "install", "--target", "all"]);
    assert!(!repo.root.join(".claude/settings.json").exists());
    assert_eq!(repo.read(".cursor/hooks.json"), broken.as_bytes());
    repo.put(".claude/settings.json", r#"{"name":"keel-reminder""#);
    repo.put(".gemini/settings.json",r#"{"hooks":{"BeforeAgent":[{"matcher":"*","hooks":[{"command":"keel hook emit --host codex"}]}]}}"#);
    let report: Value = serde_json::from_slice(&repo.fail(&["doctor"]).stdout).unwrap();
    let errors = report["errors"].to_string();
    assert!(
        errors.contains(".cursor/hooks.json")
            && errors.contains(".gemini/settings.json")
            && errors.contains(".claude/settings.json"),
        "{errors}"
    );
    repo.put(".cursor/hooks.json", "{}");
    repo.put(".claude/settings.json", "{}");
    repo.ok(&["hook", "install", "--target", "all"]);
    assert_eq!(
        repo.ok(&["doctor"])["hooks"].as_array().unwrap().len(),
        HOSTS.len()
    );
}

#[test]
fn migration_keeps_keel_and_ablation_restores_exact_host_bytes_after_conflict_checks() {
    use sha2::{Digest, Sha256};
    let repo = Repo::with_git();
    repo.ok(&["init"]);
    repo.ok(&["hook", "install", "--target", "all"]);
    repo.ok(&["hook", "install", "--host", "agy", "--compact"]);
    assert_eq!(repo.ok(&["migrate", "plan"])["conflicts"], json!([]));
    for (host, file, _) in HOSTS {
        let mut data: Value = serde_json::from_slice(&repo.read(file)).unwrap();
        let key = if host == "antigravity" {
            "orca"
        } else {
            "hooks"
        };
        data[key]["Stop"] = json!([{"command":"trellis legacy"},{"command":"keep"}]);
        data["theme"] = json!("dark");
        repo.put(file, data.to_string());
    }
    repo.ok(&["migrate", "cleanup", "--state-dir", repo.st()]);
    let mut originals = Vec::new();
    for (host, file, _) in HOSTS {
        let text = String::from_utf8(repo.read(file)).unwrap();
        assert!(text.contains(&format!("keel hook emit --host {host}")));
        if file == ANTIGRAVITY_PROJECT {
            assert!(text.contains("keel hook emit --host antigravity --compact"));
        }
        assert!(text.contains("keep") && !text.contains("trellis"));
        let bytes = format!("  {}\r\n", text.trim().replace('\n', "\r\n")).into_bytes();
        repo.put(file, &bytes);
        originals.push((file, bytes));
    }
    let report = repo.ok(&["ablate", "--state-dir", repo.st()]);
    let store = Path::new(report["snapshotDir"].as_str().unwrap());
    for (file, bytes) in &originals {
        assert_eq!(fs::read(store.join("files").join(file)).unwrap(), *bytes);
        let entry = report["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["relativePath"] == *file)
            .unwrap();
        assert_eq!(
            entry["originalSha256"],
            format!("{:x}", Sha256::digest(bytes))
        );
        let data: Value = serde_json::from_slice(&repo.read(file)).unwrap();
        let key = if *file == ANTIGRAVITY_PROJECT {
            assert!(data.get("keel-reminder").is_none());
            assert!(data.get("keel-compact").is_none());
            "orca"
        } else {
            "hooks"
        };
        assert_eq!(data[key], json!({"Stop":[{"command":"keep"}]}));
        assert_eq!(data["theme"], "dark");
    }
    let cursor = ".cursor/hooks.json";
    let after = repo.read(cursor);
    repo.put(cursor, "{}");
    repo.fail(&["restore", "--state-dir", repo.st()]);
    assert!(!repo.root.join(".keel/config.yaml").exists());
    repo.put(cursor, after);
    repo.ok(&["restore", "--state-dir", repo.st()]);
    for (file, bytes) in originals {
        assert_eq!(repo.read(file), bytes);
    }
}

#[test]
fn questions_follow_task_handoffs_and_done_is_advisory() {
    let repo = Repo::with_git();
    let task = repo.ok(&["task", "create", "Choose a format"]);
    let id = task["id"].as_str().unwrap();
    let spec = task["specFile"].as_str().unwrap();
    let initial = repo.ok(&["task", "show", id]);
    assert!(
        initial["spec"]
            .as_str()
            .unwrap()
            .contains("## Open Questions")
    );
    assert!(initial.get("openQuestions").is_none());
    repo.put(
        spec,
        "## 待决问题\n- [ ] 格式？\n- [X] 已确认\n```md\n## Open Questions\n- [ ] Example\n```\n",
    );
    let questions = json!([{"text":"格式？","resolved":false},{"text":"已确认","resolved":true}]);
    assert_eq!(repo.ok(&["task", "show", id])["openQuestions"], questions);
    assert_eq!(
        repo.ok(&["context", "--task", id, "--sessions", "0"])["task"]["openQuestions"],
        questions
    );
    let done = repo.ok(&["task", "done", id]);
    assert_eq!(done["status"], "done");
    assert!(done["openQuestionsHint"].as_str().unwrap().contains("1"));
    let meta: Value =
        serde_json::from_slice(&repo.read(&format!(".keel/tasks/{id}/meta.json"))).unwrap();
    assert!(meta.get("openQuestionsHint").is_none());
    repo.put(spec, "## Open Questions\n- [x] Resolved\n");
    assert!(
        repo.ok(&["task", "done", id])
            .get("openQuestionsHint")
            .is_none()
    );
}

#[test]
fn archived_ids_and_unknown_metadata_survive_lifecycle_changes() {
    let repo = Repo::with_git();
    let task = repo.ok(&["task", "create", "更新接口"]);
    let id = task["id"].as_str().unwrap();
    assert!(id.ends_with("-更新接口"));
    let path = format!(".keel/tasks/{id}/meta.json");
    let mut meta: Value = serde_json::from_slice(&repo.read(&path)).unwrap();
    meta["owner"] = json!({"team":"sdk"});
    repo.put(&path, meta.to_string());
    repo.ok(&["task", "done", id]);
    repo.ok(&["task", "archive", id]);
    let second = repo.ok(&["task", "create", "更新接口"]);
    assert_eq!(second["id"], format!("{id}-2"));
    repo.ok(&["task", "archive", second["id"].as_str().unwrap()]);
    repo.ok(&["task", "reopen", &format!("archive/{id}")]);
    let summary = repo.ok(&["context", "--sessions", "0", "--hotspots", "0"]);
    assert_eq!(summary["openTasks"][0]["id"], id);
    let saved: Value = serde_json::from_slice(&repo.read(&path)).unwrap();
    assert_eq!(saved["owner"], meta["owner"]);
    assert_eq!(saved["status"], "open");
}

#[test]
fn verification_explains_selection_and_cannot_confuse_staged_and_worktree() {
    let repo = Repo::with_git();
    repo.ok(&["init", "--no-skills", "--no-detect"]);
    let empty = repo.ok(&["verify"]);
    assert_eq!(empty["passed"], true);
    assert_eq!(empty["coverage"], "none");
    repo.put(".keel/config.yaml", "version: 1\nverify:\n  gates:\n  - {name: src, paths: [src/**], command: 'node check.cjs'}\n  - {name: docs, paths: [docs/**], command: echo docs}\n");
    repo.put(
        "check.cjs",
        "const fs = require('fs'); fs.writeFileSync('marker', fs.readFileSync('src/value'));",
    );
    repo.put("src/value", "staged");
    repo.put("other", "other");
    git(&repo.root, &["add", "--", "src/value", "other"]);
    repo.put("src/value", "working");
    let plan = repo.ok(&["verify", "--staged", "--plan"]);
    assert_eq!(plan["ready"], true);
    assert!(plan.get("passed").is_none());
    assert_eq!(plan["selected"][0]["matchedFiles"], json!(["src/value"]));
    assert_eq!(plan["uncovered"], json!(["other"]));
    assert_eq!(plan["skippedDetails"][0]["reason"], "no_matching_changes");
    assert!(!repo.root.join("marker").exists());
    let run = repo.ok(&["verify", "--staged"]);
    assert_eq!(run["selected"], plan["selected"]);
    assert_eq!(run["selection"], "staged");
    assert_eq!(run["executionSource"], "worktree");
    assert_eq!(run["coverage"], "partial");
    assert_eq!(run["gaps"][0]["reason"], "staged_filter_only");
    assert_eq!(repo.read("marker"), b"working");
    repo.put(
        ".keel/config.yaml",
        "verify: {gates: [{name: required, command: echo blocked, os: [], required: true}]}",
    );
    let failed: Value = serde_json::from_slice(&repo.fail(&["verify"]).stdout).unwrap();
    assert_eq!(failed["passed"], false);
    assert_eq!(failed["gaps"][0]["reason"], "platform_mismatch");
}

#[test]
fn upstream_contract_checks_consumer_against_primary_and_records_acceptance() {
    let repo = Repo::with_git();
    let sdk = repo.root.parent().unwrap().join("sdk");
    fs::create_dir(&sdk).unwrap();
    git(&sdk, &["init", "-q"]);
    let config = "version: 1\nrepos: [{name: sdk, path: ../sdk}]\ncontracts:\n  - name: public-api\n    changes: [openapi/**]\n    verify: [self:producer, sdk:contract]\nverify:\n  gates:\n    - {name: producer, command: echo producer, paths: [server/**]}\n";
    repo.put(".keel/config.yaml", config);
    repo.put("openapi/model", "current");
    put(
        &sdk.join(".keel/config.yaml"),
        "verify:\n  gates:\n    - {name: contract, paths: [src/**], command: node check.cjs}\n    - {name: unrelated, paths: [other/**], command: echo unrelated}\n",
    );
    put(
        &sdk.join("check.cjs"),
        "const fs=require('fs'); const data=fs.readFileSync(process.env.KEEL_CONTRACT_ROOT+'/openapi/model','utf8'); if(data!=='current') process.exit(2);fs.writeFileSync('seen',data);",
    );
    let preview = repo.ok(&["verify", "--git", "--plan"]);
    assert_eq!(
        preview["contracts"][0]["matchedFiles"],
        json!(["openapi/model"])
    );
    assert_eq!(preview["repos"][1]["selected"][0]["reason"], "contract");
    assert!(!sdk.join("seen").exists());
    let task = repo.ok(&["task", "create", "共享接口", "--repo", "sdk"]);
    let id = task["id"].as_str().unwrap();
    let spec = "# API\n## Acceptance Criteria\n- [ ] Schema [gate:producer]\n- [ ] SDK [gate:sdk:contract]\n- [x] Reviewed by maintainer\n- [ ] Check production\n## Handoff\nAwait the release window.\n";
    repo.put(task["specFile"].as_str().unwrap(), spec);
    let run = repo.ok(&["verify", "--task", id, "--git", "--record"]);
    assert_eq!(run["executed"], 2);
    assert_eq!(run["acceptance"]["complete"], false);
    let items = &run["acceptance"]["items"];
    assert_eq!(items[0]["state"], "passed");
    assert_eq!(items[1]["state"], "passed");
    assert_eq!(items[2]["state"], "manual");
    assert_eq!(items[3]["state"], "pending");
    assert_eq!(fs::read(sdk.join("seen")).unwrap(), b"current");
    let detail = repo.ok(&["task", "show", id]);
    assert_eq!(detail["spec"], spec);
    assert_eq!(
        detail["lastVerification"]["gates"]["sdk:contract"],
        "passed"
    );
    assert!(!detail["lastVerification"].to_string().contains("check.cjs"));
    let handoff = repo.ok(&["context", "--task", id, "--sessions", "0"]);
    assert_eq!(handoff["task"]["handoff"], "Await the release window.");
    assert_eq!(
        handoff["task"]["lastVerification"],
        detail["lastVerification"]
    );
    repo.put("openapi/model", "incompatible");
    let failed: Value = serde_json::from_slice(&repo.fail(&["verify", "--git"]).stdout).unwrap();
    assert_eq!(failed["repos"][1]["gates"][0]["exitCode"], 2);
    let done = repo.ok(&["task", "done", id]);
    assert_eq!(done["acceptance"]["unchecked"], 1);
    repo.ok(&["task", "reopen", id]);
    repo.put(".keel/config.yaml", config.replace("../sdk", "../offline"));
    let missing: Value =
        serde_json::from_slice(&repo.fail(&["verify", "--task", id, "--git"]).stdout).unwrap();
    assert_eq!(missing["skippedRepos"], json!(["sdk"]));
    assert_eq!(missing["gaps"][0]["required"], true);
    repo.put(".keel/config.yaml","repos: [{name: sdk, path: ../offline}]\nverify: {gates: [{name: simple,command: echo ok}]}");
    let partial = repo.ok(&["verify", "--task", id]);
    assert_eq!(partial["coverage"], "partial");
    assert_eq!(partial["passed"], true);
    repo.put(
        ".keel/config.yaml",
        "repos: [{name: sdk, path: ../offline, required: true}]",
    );
    repo.fail(&["verify"]);
}

#[test]
fn current_constraints_win_over_history_and_preserve_managed_index_conflicts() {
    let repo = Repo::with_git();
    repo.ok(&["init", "--no-skills", "--no-detect"]);
    repo.put(
        ".keel/config.yaml",
        "verify: {gates: [{name: rust, command: echo ok, paths: [src/**]}]}",
    );
    let active = "---\nid: new\nsummary: schema\nseverity: invariant\nstatus: active\nverifiedBy: [rust]\npaths: [src/**]\n---\nCheck schema changes.\n";
    let old = "---\nid: old\nsummary: schema\nstatus: superseded\nsupersededBy: new\n---\nschema schema schema";
    repo.put(".keel/rules/old.md", old);
    repo.put(".keel/rules/new.md", active);
    repo.put("src/model", "model");
    repo.ok(&["rules", "check", "--strict"]);
    let ctx = repo.ok(&["context", "--paths", "src/next.rs", "--sessions", "0"]);
    assert!(
        !ctx["changedFiles"]
            .as_array()
            .unwrap()
            .contains(&json!("src/next.rs"))
    );
    assert_eq!(ctx["matchedRules"]["matched"].as_array().unwrap().len(), 1);
    assert_eq!(ctx["recommendedChecks"][0]["gates"], json!(["rust"]));
    let hits = repo.ok(&[
        "mem", "search", "schema", "--intent", "current", "--source", "keel",
    ]);
    assert_eq!(hits[0]["knowledge"]["id"], "new");
    assert_eq!(hits[1]["knowledge"]["supersededBy"], "new");
    repo.put(".keel/rules/new.md", active.replace("paths:", "path:"));
    repo.fail(&["rules", "check", "--strict"]);
    repo.fail(&["rules", "match", "docs/readme.md"]);
    repo.put(".keel/rules/new.md", active.replace("[rust]", "[gone]"));
    repo.fail(&["rules", "check"]);
    repo.fail(&["rules", "add", "index", "--force", "-s", "reserved"]);
    repo.put(".keel/rules/index.md", active);
    repo.ok(&["update", "--no-skills"]);
    assert_eq!(repo.read(".keel/rules/index.md"), active.as_bytes());
}
fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

// Compare observable tool signals, not unmeasured model behavior. Each arm gets
// its own Git root, state directory and HOME, with identical seeded inputs.
#[test]
fn ablation_evidence_replay() {
    fn replay(binary: &Path, mode: &str) -> Value {
        let repo = Repo::with_git();
        repo.ok(&["init", "--no-detect"]);
        repo.put(".keel/rules/current.md",
            "---\nid: current\nsummary: Preserve the wire format\npaths: [src/**]\n---\nRead both versions.\n");
        repo.put("src/model.rs", "// change");
        let mut turns = vec![
            json!({"cwd":repo.root,"role":"user","text":"# AGENTS.md instructions for project"})
                .to_string(),
        ];
        turns.push(json!({"role":"user","text":"Keep clients compatible"}).to_string());
        for _ in 3..45 {
            turns.push(json!({"role":"assistant","text":"draft"}).to_string());
        }
        turns.push(json!({"role":"assistant","text":"Use the amberquartz mapping"}).to_string());
        put(
            &repo.home.join(".codex/sessions/replay.jsonl"),
            turns.join("\n"),
        );
        if mode == "ablated" {
            repo.ok(&["ablate", "--state-dir", repo.st()]);
            assert!(!repo.root.join(".keel/rules/current.md").exists());
        }
        let invoke = |args: &[&str]| {
            let out = repo.command_for(binary).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "{mode} {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        };
        let rules = invoke(&["rules", "match", "--git"]);
        let verify = invoke(&["verify"]);
        let sessions = invoke(&["mem", "sessions", "--scope", "project", "--source", "codex"]);
        let search = invoke(&[
            "mem",
            "search",
            "amberquartz",
            "--source",
            "codex",
            "--scope",
            "project",
        ]);
        let hit = &search["items"][0];
        let id = hit["sessionId"].as_str().unwrap();
        let shown = if let Some(turn) = hit["turn"].as_u64() {
            invoke(&["mem", "show", id, "--around", &turn.to_string()])
        } else {
            invoke(&["mem", "show", id])
        };
        if mode == "ablated" {
            repo.ok(&["restore", "--state-dir", repo.st()]);
            assert_eq!(
                repo.ok(&["rules", "match", "--git"])["matched"][0]["id"],
                "current"
            );
        }
        json!({
            "mode": mode,
            "scopedRule": rules["matched"][0]["id"] == "current",
            "noChecksExplicit": verify["coverage"] == "none" && verify["executed"] == 0,
            "usefulTitle": sessions["items"][0]["title"] == "Keep clients compatible",
            "hitInFirstRead": shown["turns"].to_string().contains("amberquartz"),
        })
    }
    let ablated = replay(Path::new(BIN), "ablated");
    assert_eq!(ablated["scopedRule"], false);
    println!("{ablated}");
    if let Some(baseline) = std::env::var_os("KEEL_BASELINE") {
        let binary = Path::new(&baseline);
        assert!(binary.is_absolute());
        println!("{}", replay(binary, "baseline"));
    }
    let current = replay(Path::new(BIN), "candidate");
    println!("{current}");
    for field in [
        "scopedRule",
        "noChecksExplicit",
        "usefulTitle",
        "hitInFirstRead",
    ] {
        assert_eq!(current[field], true, "{field}");
    }
}

#[test]
fn repeated_chinese_fixes_surface_only_as_review_candidates() {
    let repo = Repo::with_git();
    repo.put(
        ".keel/config.yaml",
        "verify: {gates: [{name: api, command: echo ok}]}",
    );
    repo.put(".keel/rules/api.md", "---\nid: api\nsummary: Wire contract\npaths: [src/**]\nverifiedBy: [api]\n---\nPreserve old clients.");
    repo.put("src/a", "first");
    git(&repo.root, &["add", "."]);
    let parent = revision(&repo.root, None, "修复接口");
    repo.put("src/a", "second");
    git(&repo.root, &["add", "."]);
    revision(&repo.root, Some(&parent), "修正序列化");
    let context = repo.ok(&["context", "--paths", "src/a", "--sessions", "0"]);
    assert_eq!(context["changedFiles"], json!([]));
    let signal = &context["reviewCandidates"][0];
    assert_eq!(signal["fixTouches"], 2);
    assert_eq!(signal["verifiedBy"], json!(["api"]));
    assert_eq!(context["hotspots"][0]["file"], "src/a");
}
fn revision(root: &Path, parent: Option<&str>, title: &str) -> String {
    let tree = git(root, &["write-tree"]);
    let mut args = vec![
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit-tree",
        &tree,
        "-m",
        title,
    ];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    let rev = git(root, &args);
    git(root, &["update-ref", "HEAD", &rev]);
    rev
}

#[test]
fn ablation_does_not_remove_the_only_restore_marker() {
    let repo = Repo::new();
    repo.ok(&["init", "--no-skills"]);
    repo.ok(&["ablate", "--dry-run", "--state-dir", repo.st()]);
    let failed = repo.fail(&["ablate", "--state-dir", repo.st()]);
    assert!(String::from_utf8_lossy(&failed.stderr).contains("so restore can still find"));
    assert!(repo.root.join(".keel/config.yaml").is_file());
    assert!(!repo.state.exists());
}

#[test]
fn orphan_home_does_not_authorize_writes_and_fallback_is_labelled() {
    let repo = Repo::new();
    fs::create_dir_all(repo.home.join(".keel/tasks")).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(BIN)
            .args(args)
            .current_dir(&repo.home)
            .env("HOME", &repo.home)
            .env("USERPROFILE", &repo.home)
            .env("KEEL_CEILING_DIRS", repo.temp.path())
            .output()
            .unwrap()
    };
    let refused = invoke(&["task", "create", "No misplaced task"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("repository"));
    assert_eq!(
        fs::read_dir(repo.home.join(".keel/tasks")).unwrap().count(),
        0
    );
    let list: Value = serde_json::from_slice(&invoke(&["--json", "rules", "list"]).stdout).unwrap();
    assert_eq!(list["rootFallback"], true);
    assert!(list["root"].is_string() && list["items"].is_array());
}

#[test]
fn init_detects_all_manifests_and_only_explicit_reset_replaces_config() {
    let repo = Repo::new();
    repo.put(
        "package.json",
        r#"{"scripts":{"lint":"lint","test":"test"}}"#,
    );
    repo.put("pnpm-lock.yaml", "");
    for name in ["Cargo.toml", "go.mod", "pyproject.toml"] {
        repo.put(name, "");
    }
    let output = repo.ok(&["init"]);
    assert_eq!(output["created"].as_array().unwrap().len(), 11);
    assert_eq!(
        fs::read_dir(repo.root.join(".agents/skills"))
            .unwrap()
            .count(),
        6
    );
    assert_eq!(
        repo.read(".agents/skills/keel-align/SKILL.md"),
        include_bytes!("../.agents/skills/keel-align/SKILL.md")
    );
    let entry = String::from_utf8(repo.read("AGENTS.md")).unwrap();
    assert!(entry.lines().any(|line| line == "@keel.md"));
    assert!(entry.contains("read ") && !entry.contains("Engineering workflow"));
    let guidance = String::from_utf8(repo.read("keel.md")).unwrap();
    for phrase in [
        "keel-align",
        "recommend defaults",
        "user's language",
        "Mermaid",
        "evidence, gaps and risks",
    ] {
        assert!(guidance.contains(phrase));
    }
    assert!(!repo.root.join("CLAUDE.md").exists());
    let cmds = output["detectedGates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gate| gate["command"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        cmds,
        [
            "pnpm lint",
            "pnpm test",
            "cargo check",
            "cargo test",
            "go vet ./...",
            "go test ./...",
            "pytest"
        ]
    );
    assert_eq!(
        repo.read(".agents/skills/keel-migrate/SKILL.md"),
        include_bytes!("../.agents/skills/keel-migrate/SKILL.md")
    );
    repo.put(".keel/config.yaml", "# mine\nverify: {gates: []}\n");
    repo.ok(&["init", "--force"]);
    assert_eq!(
        repo.read(".keel/config.yaml"),
        b"# mine\nverify: {gates: []}\n"
    );
    repo.ok(&["init", "--reset-config", "--no-detect"]);
    assert!(
        !String::from_utf8(repo.read(".keel/config.yaml"))
            .unwrap()
            .contains("# mine")
    );
    assert_eq!(repo.ok(&["doctor"])["errors"], json!([]));
}

#[test]
fn update_is_dry_run_aware_idempotent_and_touches_only_managed_templates() {
    let repo = Repo::new();
    repo.fail(&["update"]);
    repo.ok(&["init", "--no-skills"]);
    let before =
        "\u{feff}TEAM\r\n<!-- KEEL:START -->\r\nold\r\n<!-- KEEL:END -->\r\nTail without newline";
    repo.put("AGENTS.md", before);
    repo.put(".keel/tasks/task/spec.md", "task");
    repo.put(".keel/rules/user.md", "manual");
    repo.put(".keel/rules/index.md", "custom index");
    let config = repo.read(".keel/config.yaml");
    let preview = repo.ok(&["update", "--dry-run"]);
    assert_eq!(preview["created"].as_array().unwrap().len(), 6);
    assert_eq!(repo.read("AGENTS.md"), before.as_bytes());
    assert!(!repo.root.join(".agents").exists());
    repo.ok(&["update", "--no-skills"]);
    assert!(!repo.root.join(".agents").exists());
    repo.ok(&["update"]);
    let next = String::from_utf8(repo.read("AGENTS.md")).unwrap();
    assert!(next.starts_with("\u{feff}TEAM\r\n<!-- KEEL:START -->"));
    assert!(next.ends_with("<!-- KEEL:END -->\r\nTail without newline"));
    assert!(next.contains("`root`"));
    assert_eq!(repo.ok(&["update"])["updated"], json!([]));
    assert_eq!(repo.read(".keel/tasks/task/spec.md"), b"task");
    assert_eq!(repo.read(".keel/rules/user.md"), b"manual");
    assert_eq!(repo.read(".keel/config.yaml"), config);
}

#[test]
fn claude_init_adopts_existing_files_and_update_refreshes_only_managed_blocks() {
    let repo = Repo::new();
    repo.ok(&["init", "--no-skills"]);
    repo.ok(&["update", "--no-skills"]);
    assert!(!repo.root.join("CLAUDE.md").exists());
    let body = "\u{feff}Team notes\r\nTail without newline";
    repo.put("CLAUDE.md", body);
    repo.ok(&["update", "--no-skills"]);
    assert_eq!(repo.read("CLAUDE.md"), body.as_bytes());
    assert_eq!(repo.ok(&["doctor"])["errors"], json!([]));
    assert_eq!(
        repo.ok(&["init", "--no-skills"])["updated"],
        json!(["CLAUDE.md"])
    );
    let adopted = String::from_utf8(repo.read("CLAUDE.md")).unwrap();
    assert!(adopted.contains("@keel.md"));
    assert!(
        String::from_utf8(repo.read("keel.md"))
            .unwrap()
            .contains("keel-align")
    );
    assert!(adopted.starts_with(&format!("{body}\r\n\r\n<!-- KEEL:START -->\r\n")));
    assert!(!adopted.replace("\r\n", "").contains('\n'));
    assert_eq!(repo.ok(&["init", "--no-skills"])["updated"], json!([]));

    let stale = "Team\r\n<!-- KEEL:START -->\r\nold\r\n<!-- KEEL:END -->\r\nTail";
    repo.put("CLAUDE.md", stale);
    let preview = repo.ok(&["update", "--dry-run", "--no-skills"]);
    assert_eq!(preview["updated"], json!(["CLAUDE.md"]));
    assert_eq!(repo.read("CLAUDE.md"), stale.as_bytes());
    assert_eq!(
        repo.ok(&["update", "--no-skills"])["updated"],
        preview["updated"]
    );
    let refreshed = String::from_utf8(repo.read("CLAUDE.md")).unwrap();
    let template = String::from_utf8(repo.read("AGENTS.md"))
        .unwrap()
        .replace('\n', "\r\n");
    assert_eq!(refreshed, format!("Team\r\n{template}Tail"));
    assert!(refreshed.contains("@keel.md"));
    assert!(
        String::from_utf8(repo.read("keel.md"))
            .unwrap()
            .contains("`keel rules add`")
    );
    assert_eq!(repo.ok(&["doctor"])["errors"], json!([]));
}

#[test]
fn setup_rejects_linked_claude_guidance_before_reading_or_writing() {
    let repo = Repo::new();
    let outside = repo.temp.path().join("outside");
    let guidance = outside.join("CLAUDE.md");
    let link = repo.root.join("CLAUDE.md");
    put(&guidance, b"\xff");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&guidance, &link).unwrap();
    #[cfg(windows)]
    if let Err(err) = std::os::windows::fs::symlink_file(&guidance, &link) {
        // Without file-symlink privileges, a junction exercises the same preflight check.
        assert_eq!(err.raw_os_error(), Some(1314), "{err}");
        link_dir(&link, &outside);
    }

    for command in ["init", "update"] {
        if command == "update" {
            repo.put(".keel/config.yaml", "version: 1\n");
        }
        let out = repo.fail(&[command]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("Refusing symbolic link in Keel write path: CLAUDE.md"),
            "{err}"
        );
        assert!(!repo.root.join("AGENTS.md").exists());
        assert!(!repo.root.join(".agents").exists());
        assert!(!repo.root.join(".keel/rules").exists());
        assert_eq!(repo.root.join(".keel").exists(), command == "update");
    }
    assert_eq!(fs::read(guidance).unwrap(), b"\xff");
}

#[test]
fn bad_claude_markers_stop_init_update_and_ablation_before_mutation() {
    let repo = Repo::new();
    for invalid in ["<!-- KEEL:START -->", "<!-- TRELLIS:START -->"] {
        repo.put("CLAUDE.md", invalid);
        repo.fail(&["init", "--claude"]);
        assert_eq!(repo.read("CLAUDE.md"), invalid.as_bytes());
        assert!(!repo.root.join("AGENTS.md").exists());
        assert!(!repo.root.join(".keel").exists());
    }
    repo.put("CLAUDE.md", "Team");
    repo.ok(&["init", "--no-skills"]);
    let agents = "<!-- KEEL:START -->\nold\n<!-- KEEL:END -->\n";
    repo.put("AGENTS.md", agents);
    for (invalid, error) in [
        ("<!-- KEEL:START -->", "Unpaired"),
        ("<!-- KEEL:STRT -->", "Malformed"),
        (
            "<!-- KEEL:START --><!-- TRELLIS:START --><!-- KEEL:END --><!-- TRELLIS:END -->",
            "Overlapping",
        ),
    ] {
        repo.put("CLAUDE.md", invalid);
        let out = repo.fail(&["doctor"]);
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let message = report["errors"][0].as_str().unwrap();
        assert!(message.contains(error) && message.contains("CLAUDE.md"));
        repo.fail(&["update"]);
        repo.fail(&["ablate", "--state-dir", repo.st()]);
        assert_eq!(repo.read("CLAUDE.md"), invalid.as_bytes());
        assert_eq!(repo.read("AGENTS.md"), agents.as_bytes());
        assert!(repo.root.join(".keel/config.yaml").is_file());
        assert!(!repo.root.join(".agents").exists());
        assert!(!repo.state.exists());
    }
}

#[test]
fn malformed_markers_never_partially_initialize_or_upgrade_a_repository() {
    let repo = Repo::new();
    let start = "<!-- KEEL:START -->";
    let end = "<!-- KEEL:END -->";
    for text in [
        start.into(),
        end.into(),
        format!("{end}{start}"),
        format!("{start}{start}{end}{end}"),
        format!("{start}{end}{start}{end}"),
        "<!-- KEEL:STRT -->".into(),
    ] {
        repo.put("AGENTS.md", &text);
        let out = repo.fail(&["init", "--force", "--reset-config"]);
        assert!(out.stdout.is_empty());
        assert_eq!(repo.read("AGENTS.md"), text.as_bytes());
        assert!(!repo.root.join(".keel").exists());
    }
    repo.put(".keel/config.yaml", "version: 1");
    repo.put(".keel/rules/index.md", "untouched");
    repo.fail(&["update"]);
    assert_eq!(repo.read(".keel/rules/index.md"), b"untouched");
    assert!(!repo.root.join(".agents").exists());
}

#[test]
fn doctor_collects_all_config_and_rule_problems_and_verify_fails_closed() {
    let repo = Repo::new();
    let absent: Value = serde_json::from_slice(&repo.fail(&["doctor"]).stdout).unwrap();
    assert!(absent["errors"].as_array().unwrap().len() >= 5);
    repo.ok(&["init"]);
    repo.put(".keel/config.yaml","verify:\n  gates:\n    - {name: x, command: 'echo bad > ran'}\n    - {name: x, cmd: ignored, command: ' ', timeoutMs: 30s, maxOutputChars: -1, paths: [false]}\nmemory: {sources: 42}\nunknown: true");
    repo.put(
        ".keel/rules/stale.md",
        "---\nid: stale\nsummary: lonely\npaths: [missing/**]\n---\nScoped reason",
    );
    repo.put(".keel/rules/bad.md", "# missing");
    let report: Value = serde_json::from_slice(&repo.fail(&["doctor"]).stdout).unwrap();
    let errors = report["errors"].to_string();
    for part in [
        ".cmd",
        "timeoutMs",
        "maxOutputChars",
        ".command",
        "duplicate gate",
        ".unknown",
        "memory.sources",
        ".paths",
        "frontmatter",
    ] {
        assert!(errors.contains(part), "{errors}");
    }
    assert_eq!(report["warnings"].as_array().unwrap().len(), 1);
    assert!(repo.fail(&["verify"]).stdout.is_empty());
    assert!(!repo.root.join("ran").exists());
    repo.put(".keel/config.yaml", "version: 1");
    fs::remove_file(repo.root.join(".keel/rules/bad.md")).unwrap();
    assert_eq!(repo.ok(&["doctor"])["errors"], json!([]));
    repo.fail(&["rules", "check", "--strict"]);
    repo.ok(&["rules", "check", "--stale"]);
}

#[test]
fn tasks_and_rules_round_trip_via_real_cli_and_reject_bad_ids() {
    let repo = Repo::with_git();
    let rule = repo.ok(&[
        "rules",
        "add",
        "My Rule",
        "-s",
        "a summary",
        "--severity",
        "adr",
        "--paths",
        "src/**",
        "--body",
        "why",
    ]);
    assert_eq!(rule["id"], "my-rule");
    let mut rule = rule.as_object().unwrap().clone();
    rule.remove("root");
    rule.remove("rootFallback");
    assert_eq!(repo.ok(&["rules", "list"]), json!([rule]));
    assert_eq!(
        repo.ok(&["rules", "match", "src/file", "--no-global"])["matched"],
        json!([rule])
    );
    let created = repo.ok(&["task", "create", "A task", "--slug", "2026-12-02-Unique"]);
    let id = created["id"].as_str().unwrap();
    assert_eq!(&id[10..], "-unique");
    assert!(created.get("distillHint").is_none());
    assert!(
        repo.ok(&["task", "show", id])["spec"]
            .as_str()
            .unwrap()
            .contains("A task")
    );
    let done = repo.ok(&["task", "done", id]);
    assert!(done.get("openQuestionsHint").is_none());
    let hint = done["distillHint"].as_str().unwrap();
    assert!(hint.contains("`keel verify`") && hint.contains("`keel rules add --paths`"));
    assert!(!hint.contains("Hotspots:"));
    let listed = repo.ok(&["task", "list", "--status", "done"]);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert!(listed[0].get("distillHint").is_none());
    assert_eq!(repo.ok(&["task", "show", id]).get("distillHint"), None);
    assert!(
        repo.ok(&["task", "reopen", id])
            .get("distillHint")
            .is_none()
    );
    assert!(
        repo.ok(&["task", "archive", id])
            .get("distillHint")
            .is_none()
    );
    assert_eq!(repo.ok(&["task", "list"]), json!([]));
    assert_eq!(repo.ok(&["task", "list", "--all"])[0]["status"], "done");
    repo.ok(&["task", "show", &format!("archive/{id}")]);
    for id in ["../outside", "C:/tmp/task", "/abs", r"..\other"] {
        for command in ["show", "done", "archive"] {
            assert!(repo.fail(&["task", command, id]).stdout.is_empty());
        }
    }
}

#[test]
fn task_done_suggests_hotspots_from_working_changes_or_the_latest_commit() {
    let repo = Repo::new();
    let root = &repo.root;
    git(root, &["init", "-q"]);
    let files = [
        "hotspot-1.rs",
        "hotspot-2.rs",
        "hotspot-3.rs",
        "hotspot-4.rs",
        "hotspot-5.rs",
    ];
    for file in files {
        repo.put(file, "before");
    }
    git(root, &["add", "."]);
    let first = revision(root, None, "fix: baseline");
    repo.put(files[0], "after");
    git(root, &["add", files[0]]);
    revision(root, Some(&first), "fix: regression");
    let created = repo.ok(&["task", "create", "Hotspot test"]);
    let id = created["id"].as_str().unwrap();
    let assert_hotspots = |expected: &str| {
        let done = repo.ok(&["task", "done", id]);
        let hint = done["distillHint"].as_str().unwrap();
        assert!(hint.ends_with(expected), "{hint}");
    };

    assert_eq!(repo.ok(&["hotspots"])[3]["file"], files[3]);
    repo.put(files[3], "unstaged edit");
    assert_hotspots("Hotspots: hotspot-4.rs");
    for file in &files[1..] {
        repo.put(file, "unstaged edit");
    }
    assert_hotspots("Hotspots: hotspot-2.rs, hotspot-3.rs, hotspot-4.rs");
    for file in &files[1..] {
        repo.put(file, "before");
    }
    assert_hotspots("Hotspots: hotspot-1.rs");
}

#[test]
fn nested_monorepo_scopes_base_staged_untracked_gates_and_hotspots() {
    let mut repo = Repo::new();
    let top = repo.root.clone();
    let sub = top.join("packages/app");
    git(&top, &["init", "-q"]);
    repo.put("packages/app/src/name.rs", "original");
    repo.put("outside.txt", "outside");
    git(&top, &["add", "."]);
    let first = revision(&top, None, "initial");
    repo.put("packages/app/src/name.rs", "updated");
    repo.put("outside.txt", "also changed");
    git(&top, &["add", "."]);
    revision(&top, Some(&first), "fix: regression");
    repo.root = sub;
    repo.ok(&["init", "--no-skills"]);
    repo.ok(&["rules", "add", "api", "-s", "scoped", "-p", "src/**"]);
    repo.put(".keel/config.yaml","verify: {gates: [{name: api, command: echo api, paths: [src/**]}, {name: web, command: echo web, paths: [web/**]}]}");
    repo.put("web/staged", "staged");
    git(&top, &["add", "packages/app/web"]);
    repo.put("untracked", "new");
    assert_eq!(
        repo.ok(&["rules", "match", "--base", &first])["targets"],
        json!(["src/name.rs"])
    );
    assert_eq!(
        repo.ok(&["rules", "match", "--staged"])["targets"],
        json!(["web/staged"])
    );
    assert_eq!(repo.ok(&["verify", "--staged"])["skipped"], json!(["api"]));
    assert_eq!(
        repo.ok(&["verify", "--base", &first])["skipped"],
        json!(["web"])
    );
    assert_eq!(
        repo.ok(&["verify", "--git", "-g", "api", "web"])["gates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    repo.fail(&["verify", "--base", "missing-ref"]);
    assert!(
        repo.ok(&["rules", "match", "--git"])["targets"]
            .as_array()
            .unwrap()
            .contains(&json!("untracked"))
    );
    let ranked = repo.ok(&["hotspots", "--limit", "1"]);
    assert_eq!(ranked[0]["file"], "src/name.rs");
    assert_eq!(ranked[0]["score"], 5);
}

#[test]
fn memory_filters_all_seven_sources_and_streams_gemini_without_partial_results() {
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "memory: {sources: [custom]}");
    repo.put(".keel/rules/document.md", "project needle");
    repo.put("custom/note.md", "other needle");
    let root = &repo.root;
    let query = "needle";
    for (file, frame) in [
        (
            ".claude/projects/a/a.jsonl",
            json!({"role":"user","text":query,"cwd":root}),
        ),
        (
            ".codex/sessions/a.jsonl",
            json!({"payload":{"role":"user","text":query,"cwd":root}}),
        ),
        (
            ".local/share/opencode/chat.jsonl",
            json!({"role":"assistant","text":query}),
        ),
        (
            ".gemini/antigravity/brain/id/.system_generated/logs/transcript.jsonl",
            json!({"type":"USER_INPUT","content":query,"created_at":"now","workspace":root}),
        ),
    ] {
        put(&repo.home.join(file), format!("bad\n{frame}\n"));
    }
    let chat = repo.home.join(".gemini/tmp/proj/chats");
    put(
        &chat.join("yes.json"),
        format!(
            r#"{{"messages":[{{"type":"gemini","content":{{"parts":[{{"text":"needle"}}]}}}},{{"type":"model","text":"second"}}],"metadata":{{"cwd":{}}}}}"#,
            json!(root)
        ),
    );
    put(
        &chat.join("bad.json"),
        r#"{"messages":[{"type":"user","text":"needle"}],"late": "#,
    );
    put(
        &chat.join("foreign.json"),
        json!({"cwd":repo.home,"messages":[{"type":"user","text":"needle"}]}).to_string(),
    );
    assert_eq!(repo.ok(&["mem", "sources"]).as_array().unwrap().len(), 7);
    assert_eq!(
        repo.ok(&["mem", "sources", "--source", "gemini"])[0]["sessionCount"],
        2
    );
    let sessions = repo.ok(&["mem", "sessions", "--scope", "project"]);
    assert_eq!(sessions.as_array().unwrap().len(), 6);
    let hits = repo.ok(&["mem", "search", query, "--scope", "all"]);
    assert_eq!(hits.as_array().unwrap().len(), 8);
    assert!(hits[0]["score"].as_f64().unwrap() > 0.0);
    for source in ["keel", "custom"] {
        let row = hits
            .as_array()
            .unwrap()
            .iter()
            .find(|hit| hit["source"] == source)
            .unwrap();
        assert!(row["score"].as_f64().unwrap() > 5.0);
    }
    let gemini = repo.ok(&[
        "mem", "search", query, "--source", "gemini", "--scope", "project",
    ]);
    assert!(gemini[0]["score"].as_f64().unwrap() > 0.0);
    let id = gemini[0]["sessionId"].as_str().unwrap();
    let detail = repo.ok(&["mem", "show", &id[id.len() - 10..], "-n", "1"]);
    assert_eq!(detail["summary"]["turnCount"], 2);
    assert_eq!(
        detail["turns"],
        json!([{"role":"assistant","text":"needle"}])
    );
    repo.fail(&["mem", "show", "not-found"]);
}

#[test]
fn renamed_files_select_rules_and_gates_for_both_directories() {
    let repo = Repo::with_git();
    repo.put("old/item.txt", "unchanged contents\n");
    repo.put(".keel/config.yaml", "verify:\n  gates:\n  - {name: old, command: echo old, paths: [old/**]}\n  - {name: new, command: echo new, paths: [new/**]}\n");
    for name in ["old", "new"] {
        repo.put(&format!(".keel/rules/{name}.md"), format!("---\nid: {name}\nsummary: {name}\npaths: [{name}/**]\n---\n"));
    }
    git(&repo.root, &["add", "."]);
    let base = revision(&repo.root, None, "baseline");
    fs::create_dir(repo.root.join("new")).unwrap();
    git(&repo.root, &["mv", "old/item.txt", "new/item.txt"]);
    // Respect the user's rename configuration without losing the deleted side.
    git(&repo.root, &["config", "diff.renames", "true"]);
    let check = |selection: &[&str]| {
        let mut args = vec!["rules", "match"];
        args.extend_from_slice(selection);
        let rules = repo.ok(&args);
        assert_eq!(rules["targets"], json!(["new/item.txt", "old/item.txt"]));
        assert_eq!(rules["matched"].as_array().unwrap().len(), 2);
        let mut args = vec!["verify"];
        args.extend_from_slice(selection);
        let report = repo.ok(&args);
        assert_eq!(report["passed"], true);
        assert_eq!(report["gates"].as_array().unwrap().len(), 2);
        assert_eq!(report["skipped"], json!([]));
    };
    check(&["--git"]);
    check(&["--staged"]);
    revision(&repo.root, Some(&base), "move file");
    check(&["--base", &base]);
}

#[test]
fn linked_memory_results_identify_the_root_needed_by_show() {
    let mut repo = Repo::new();
    let peer = repo.temp.path().join("peer");
    let notes = repo.temp.path().join("external-notes");
    repo.put(".keel/config.yaml", "version: 1\n");
    put(&peer.join(".keel/config.yaml"), "version: 1\nmemory: {sources: [../external-notes]}\n");
    put(&peer.join(".keel/rules/topic.md"), "linkedneedle rule body");
    put(&notes.join("topic.md"), "linkedneedle custom body");
    let base = repo.root.clone();
    for source in ["keel", "custom"] {
        let hits = repo.ok(&["mem", "search", "linkedneedle", "--source", source, "--repo", peer.to_str().unwrap()]);
        assert_eq!(hits.as_array().unwrap().len(), 1);
        let hit = &hits[0];
        let owner = hit["root"].as_str().unwrap();
        assert_eq!(Path::new(owner).canonicalize().unwrap(), peer.canonicalize().unwrap());
        let sessions = repo.ok(&["mem", "sessions", "--source", source, "--repo", peer.to_str().unwrap()]);
        assert_eq!(sessions[0]["root"], hit["root"]);
        repo.root = PathBuf::from(owner);
        let shown = repo.ok(&["mem", "show", hit["sessionId"].as_str().unwrap()]);
        assert_eq!(shown["summary"]["id"], hit["sessionId"]);
        assert!(shown["turns"][0]["text"].as_str().unwrap().contains("linkedneedle"));
        let shown = repo.ok(&["mem", "show", sessions[0]["id"].as_str().unwrap()]);
        assert_eq!(shown["summary"]["id"], sessions[0]["id"]);
        repo.root.clone_from(&base);
    }
}

#[test]
fn memory_search_excludes_active_sessions_and_echoes_but_leaves_show_intact() {
    let repo = Repo::new();
    for (stem, text) in [
        ("rollout-long-thread-1111", "needle active codex"),
        ("claude-2222", "needle active claude"),
        ("manual-3333", "needle active override"),
        ("history", "needle historical"),
    ] {
        let mut turns = json!({"role":"user","text":text}).to_string();
        if stem == "history" {
            for text in [
                "needle needle useful",
                "Ran `keel mem search --scope project -n 5 'needle'` (needle needle needle)",
            ] {
                turns.push('\n');
                turns.push_str(&json!({"role":"assistant","text":text}).to_string());
            }
        }
        put(
            &repo.home.join(format!(".codex/sessions/{stem}.jsonl")),
            turns,
        );
    }
    let run = |extra: &[&str]| -> Value {
        let out = repo
            .command()
            .args(["mem", "search", "needle", "--source", "codex"])
            .args(extra)
            .env("CODEX_THREAD_ID", "thread-1111")
            .env("CLAUDE_SESSION_ID", "claude-2222")
            .env("KEEL_MEM_EXCLUDE_SESSION", "manual-3333")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let response: Value = serde_json::from_slice(&out.stdout).unwrap();
        response["items"].clone()
    };
    let default = run(&[]);
    assert_eq!(default.as_array().unwrap().len(), 1);
    let note = default[0]["snippet"].as_str().unwrap();
    assert!(note.contains("needle") && !note.contains("mem search"));
    let id = default[0]["sessionId"].as_str().unwrap();
    let suffix = id.rsplit_once('-').unwrap().1;
    assert_eq!(run(&["--exclude-session", suffix]), json!([]));
    assert_eq!(repo.ok(&["mem", "show", id])["summary"]["turnCount"], 3);
    assert_eq!(run(&["--include-active"]).as_array().unwrap().len(), 4);
    let included = run(&[
        "--include-active",
        "--exclude-session",
        id,
        "--exclude-session",
        "thread-1111",
    ]);
    assert_eq!(included.as_array().unwrap().len(), 2);
    assert!(included.as_array().unwrap().iter().all(|hit| matches!(
        hit["snippet"].as_str(),
        Some("needle active claude" | "needle active override")
    )));
    for args in [
        vec!["mem", "search", "needle", "--source", "task"],
        vec!["mem", "sessions", "--source", "docs", "--limit", "0"],
        vec!["mem", "sources", "--source", "rules"],
    ] {
        let err = repo.fail(&args);
        assert!(err.stdout.is_empty());
        let err = String::from_utf8(err.stderr).unwrap();
        assert!(err.contains("keel, claude, codex, opencode, antigravity, gemini, custom"));
        assert!(err.contains("Tasks and rules use `keel`"));
    }
}

#[test]
fn verify_limits_unicode_output_and_marks_only_timeouts() {
    let repo = Repo::new();
    repo.put("script.cjs", "process.stdout.write('1234🚀文end')");
    repo.put(".keel/config.yaml","verify:\n  gates:\n  - {name: bounded, command: node script.cjs, maxOutputChars: 5}\n  - {name: watch, command: 'node -e \"setTimeout(()=>{},60000)\"', timeoutMs: 300}\n  - {name: last, command: echo last}\n");
    let report: Value =
        serde_json::from_slice(&repo.fail(&["verify", "--jobs", "1", "--fail-fast"]).stdout)
            .unwrap();
    let gates = report["gates"].as_array().unwrap();
    assert_eq!(gates.len(), 2);
    assert_eq!(gates[0]["output"], "[truncated: omitted 4 chars]\n🚀文end");
    assert!(gates[0].get("timedOut").is_none());
    assert_eq!(gates[1]["exitCode"], 124);
    assert_eq!(gates[1]["timedOut"], true);
    assert_eq!(gates[1]["output"], "[timed out after 300ms]");
}

#[test]
fn migrate_scan_plan_and_cleanup_preserve_mixed_hooks_and_restore_exact_bytes() {
    use sha2::{Digest, Sha256};
    let repo = Repo::with_git();
    let legacy = "<!-- TRELLIS:START -->\r\nlegacy\r\n<!-- TRELLIS:END -->\r\n";
    let keep = "<!-- KEEL:START -->\r\nactive\r\n<!-- KEEL:END -->\r\n";
    let agents = format!("Prose\r\n{legacy}{keep}{legacy}Tail");
    repo.put("CLAUDE.md", keep);
    assert!(
        repo.ok(&["migrate", "scan"])["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["path"] != "CLAUDE.md" || item["category"] == "rule-source")
    );
    assert_eq!(
        repo.ok(&["migrate", "cleanup", "--dry-run", "--state-dir", repo.st()])["entries"],
        json!([])
    );
    for (name, text) in [
        ("AGENTS.md", agents.as_str()),
        ("CLAUDE.md", &format!("Hi\r\n{legacy}{keep}Bye")),
        (".claude/agents/trellis-old/AGENT.md", "old"),
        (".codex/agents/trellis-old.toml", "old"),
        (".cursor/commands/trellis-old.md", "old"),
        (".agents/skills/trellis-old/SKILL.md", "old"),
        (".agents/skills/team/SKILL.md", "keep"),
        (".cursor/hooks/check.sh", "run trellis"),
        (".claude/hooks/init.sh", "trellis init"),
        (".codex/hooks/nested/tool.py", "import trellis"),
        (".cursorrules", "old"),
        (
            ".cursor/rules/r.mdc",
            "---\nglobs: 'src/*.{ts,tsx}, web/**'\n---\n",
        ),
        (".trellis/tasks/archive/one/spec.md", "archived"),
        (".windsurfrules", "source"),
        (".specify/memory/constitution.md", "source"),
        ("_bmad/templates/one.md", "source"),
        ("docs/adr/one.md", "memory"),
        (".github/copilot-instructions.md", "keep"),
        ("package.json", r#"{"scripts":{"lint":"eslint ."}}"#),
    ] {
        repo.put(name, text);
    }
    repo.put(".trellis/data.bin", [0, 22, 255]);
    fs::create_dir_all(repo.root.join(".trellis/empty/deep")).unwrap();
    let settings = [
        ".gemini/settings.json",
        ".codex/hooks.json",
        ".cursor/hooks.json",
        ".claude/settings.json",
    ];
    let preserve =
        json!({"command":"vendor/hooks/check.sh","description":"Trellis prose is not a command"});
    for file in settings {
        repo.put(file,json!({"theme":"trellis","hooks":{"Stop":[{"hooks":[{"command":"python .codex/hooks/nested/tool.py"},preserve]}],"Other":[{"command":".cursor/hooks/check.sh"},preserve]}}).to_string());
    }
    let scan = repo.ok(&["migrate", "scan"]);
    let items = scan["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|item| item["globs"] == json!(["src/*.{ts,tsx}", "web/**"]))
    );
    let plan = repo.ok(&["migrate", "plan"]);
    assert_eq!(plan["suggestedGates"][0]["command"], "npm run lint");
    assert_eq!(
        plan["suggestedMemorySources"],
        json!([".trellis/tasks/archive", "docs/adr"])
    );
    let preview = repo.ok(&["migrate", "cleanup", "--state-dir", repo.st(), "--dry-run"]);
    assert!(!repo.state.exists());
    let originals: Vec<_> = preview["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let name = entry["relativePath"].as_str().unwrap();
            (name, repo.read(name))
        })
        .collect();
    let applied = repo.ok(&["migrate", "cleanup", "--state-dir", repo.st()]);
    assert_eq!(preview["entries"], applied["entries"]);
    assert!(!repo.root.join(".trellis").exists());
    assert!(!repo.root.join(".agents/skills/trellis-old").exists());
    assert_eq!(repo.read(".agents/skills/team/SKILL.md"), b"keep");
    assert_eq!(
        repo.read("AGENTS.md"),
        format!("Prose\r\n{keep}Tail").as_bytes()
    );
    assert_eq!(
        repo.read("CLAUDE.md"),
        format!("Hi\r\n{keep}Bye").as_bytes()
    );
    for name in settings {
        assert_eq!(
            serde_json::from_slice::<Value>(&repo.read(name)).unwrap(),
            json!({"theme":"trellis","hooks":{"Stop":[{"hooks":[preserve]}],"Other":[preserve]}})
        );
    }
    let store = Path::new(applied["snapshotDir"].as_str().unwrap());
    for (entry, (name, bytes)) in applied["entries"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&originals)
    {
        assert_eq!(fs::read(store.join("files").join(name)).unwrap(), *bytes);
        assert_eq!(
            entry["originalSha256"],
            format!("{:x}", Sha256::digest(bytes))
        );
    }
    repo.ok(&["migrate", "rollback", "--state-dir", repo.st(), "--dry-run"]);
    assert!(store.exists());
    repo.put("CLAUDE.md", "post cleanup");
    repo.fail(&["migrate", "rollback", "--state-dir", repo.st()]);
    assert!(!repo.root.join(".cursorrules").exists());
    repo.ok(&["migrate", "rollback", "--state-dir", repo.st(), "--force"]);
    for (name, bytes) in originals {
        assert_eq!(repo.read(name), bytes);
    }
    assert!(repo.root.join(".trellis/empty/deep").is_dir());
    assert!(!store.exists());
}

#[test]
fn corrupt_late_backup_and_tampered_manifest_are_never_force_restored() {
    let repo = Repo::with_git();
    repo.put(".cursorrules", "first");
    repo.put(".trellis/last", "last");
    let report = repo.ok(&["migrate", "cleanup", "--state-dir", repo.st()]);
    let store = Path::new(report["snapshotDir"].as_str().unwrap());
    put(&store.join("files/.trellis/last"), "tampered");
    repo.fail(&["migrate", "rollback", "--state-dir", repo.st(), "--force"]);
    assert!(!repo.root.join(".cursorrules").exists());
    assert!(!repo.root.join(".trellis").exists());
    put(&store.join("files/.trellis/last"), "last");
    let manifest = store.join("manifest.json");
    let before = fs::read(&manifest).unwrap();
    for path in ["../outside", "C:/windows", ".git/config"] {
        let mut data: Value = serde_json::from_slice(&before).unwrap();
        data["entries"][1]["relativePath"] = json!(path);
        put(&manifest, data.to_string());
        repo.fail(&["migrate", "rollback", "--state-dir", repo.st(), "--force"]);
        assert!(!repo.root.join(".cursorrules").exists());
    }
    put(&manifest, before);
    repo.ok(&["migrate", "rollback", "--state-dir", repo.st()]);
}

#[test]
fn guidance_update_migrates_inline_blocks_and_refuses_unmanaged_sidecars() {
    let repo = Repo::with_git();
    let before = "Team\r\n<!-- KEEL:START -->\r\nold guidance\r\n<!-- KEEL:END -->\r\nTail";
    repo.put("AGENTS.md", before);
    repo.put(".keel/config.yaml", "version: 1\n");
    let preview = repo.ok(&["update", "--dry-run", "--no-skills"]);
    assert!(
        preview["created"]
            .as_array()
            .unwrap()
            .contains(&json!("keel.md"))
    );
    assert!(!repo.root.join("keel.md").exists());
    repo.put("keel.md", "team notes");
    repo.fail(&["update"]);
    assert_eq!(repo.read("AGENTS.md"), before.as_bytes());
    assert_eq!(repo.read("keel.md"), b"team notes");
    repo.put("keel.md", before);
    repo.ok(&["update", "--no-skills"]);
    for file in ["AGENTS.md", "keel.md"] {
        let text = String::from_utf8(repo.read(file)).unwrap();
        assert!(text.starts_with("Team\r\n") && text.ends_with("\r\nTail"));
        assert!(!text.replace("\r\n", "").contains('\n'));
        assert_eq!(text.contains("@keel.md"), file == "AGENTS.md");
    }
    assert_eq!(repo.ok(&["update", "--no-skills"])["updated"], json!([]));
    repo.put("keel.md", "missing managed block");
    repo.fail(&["doctor"]);
}

#[test]
fn global_guidance_is_explicit_per_host_and_respects_magpie() {
    let repo = Repo::new();
    let worktree = repo.home.join("orca/workspaces/project/topic");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join(".git"), "gitdir: unavailable\n").unwrap();
    fs::write(worktree.join("AGENTS.md"), "Unrelated project").unwrap();
    let run = |host: &str, dry_run: bool| {
        let mut command = repo.unrooted_command(Path::new(BIN));
        command.current_dir(&worktree);
        command.args(["--json", "update", "--global", "--host", host]);
        if dry_run {
            command.arg("--dry-run");
        }
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    for (host, folder, file) in [
        ("codex", ".codex", "AGENTS.md"),
        ("claude", ".claude", "CLAUDE.md"),
        ("antigravity", ".gemini", "GEMINI.md"),
    ] {
        let directory = repo.home.join(folder);
        let entry = directory.join(file);
        let guide = directory.join("keel.md");
        assert_eq!(run(host, true)["created"], json!(["keel.md", file]));
        assert!(!directory.exists());
        fs::create_dir(&directory).unwrap();
        let legacy = "My instructions\n\n<!-- KEEL:START -->\n@keel.md\n<!-- KEEL:END -->\n";
        fs::write(&entry, legacy).unwrap();
        assert_eq!(run(host, true)["updated"], json!([file]));
        assert_eq!(fs::read_to_string(&entry).unwrap(), legacy);
        run(host, false);
        let text = fs::read_to_string(&entry).unwrap();
        assert!(text.starts_with("My instructions\n\n"));
        assert!(!text.contains("@keel.md"));
        let reference = format!("@~/{folder}/keel.md");
        assert_eq!(text.matches(&reference).count(), 1);
        assert_eq!(repo.home.join(&reference[3..]), guide);
        assert!(
            fs::read_to_string(&guide)
                .unwrap()
                .contains("KEEL_COMPACT_STORAGE")
        );
        assert_eq!(run(host, false)["updated"], json!([]));
        let managed = "<!-- magpie:begin -->\nshared\n<!-- magpie:end -->\nPersonal";
        fs::write(&entry, managed).unwrap();
        let report = run(host, false);
        let shared = report["magpieInstructions"].as_str().unwrap();
        assert!(!shared.contains("@keel.md"));
        assert!(shared.contains(&reference[1..]));
        let host_entry = report["magpieHostInstructions"].as_str().unwrap();
        assert_eq!(
            host_entry,
            text.trim_start_matches("My instructions\n\n").trim_end()
        );
        assert_eq!(fs::read_to_string(&entry).unwrap(), managed);
        assert!(!directory.join(".keel").exists());
    }
    repo.fail(&["update", "--global", "--host", "codex"]);
    assert!(!worktree.join("keel.md").exists());
    assert_eq!(
        fs::read_to_string(worktree.join("AGENTS.md")).unwrap(),
        "Unrelated project"
    );
}

#[test]
fn redirected_global_guidance_uses_the_selected_host_directory_not_the_worktree() {
    let repo = Repo::new();
    repo.put("keel.md", "project only");
    for (host, variable, file) in [
        ("codex", "CODEX_HOME", "AGENTS.md"),
        ("claude", "CLAUDE_CONFIG_DIR", "CLAUDE.md"),
    ] {
        let directory = repo.home.join(format!("custom {host} 文"));
        let result = repo
            .unrooted_command(Path::new(BIN))
            .current_dir(&repo.root)
            .env(variable, &directory)
            .args(["--json", "update", "--global", "--host", host])
            .output()
            .unwrap();
        assert!(result.status.success());
        let text = fs::read_to_string(directory.join(file)).unwrap();
        assert!(text.contains(&format!("${variable}/keel.md")));
        assert!(!text.contains("@keel.md") && !text.contains("@~/"));
        assert!(directory.join("keel.md").is_file());
    }
    assert_eq!(repo.read("keel.md"), b"project only");
}

#[test]
fn ablate_status_restore_preview_and_conflict_handling_use_the_same_external_store() {
    let repo = Repo::with_git();
    repo.put("AGENTS.md", "team body without newline");
    repo.ok(&["init"]);
    let before = repo.read("AGENTS.md");
    let guide = repo.read("keel.md");
    let config = repo.read(".keel/config.yaml");
    let copy = repo.temp.path().join("hardlink");
    fs::hard_link(repo.root.join("AGENTS.md"), &copy).unwrap();
    assert_eq!(
        repo.ok(&["ablate", "status", "--state-dir", repo.st()])["ablated"],
        false
    );
    repo.ok(&["ablate", "--dry-run", "--state-dir", repo.st()]);
    assert!(!repo.state.exists());
    repo.fail(&[
        "ablate",
        "--state-dir",
        repo.root.join("internal").to_str().unwrap(),
    ]);
    assert!(!repo.root.join("internal").exists());
    let output = repo.ok(&["ablate", "--state-dir", repo.st()]);
    assert!(output["entries"].as_array().unwrap().len() >= 9);
    assert!(!repo.root.join("keel.md").exists());
    assert!(!repo.root.join(".keel").exists());
    assert!(!repo.root.join(".agents/skills/keel-plan").exists());
    assert_eq!(fs::read(copy).unwrap(), before);
    let after = repo.read("AGENTS.md");
    assert!(
        String::from_utf8(after.clone())
            .unwrap()
            .contains("team body")
    );
    assert!(!String::from_utf8(after.clone()).unwrap().contains("KEEL:"));
    let copy = repo.temp.path().join("hardlink-during");
    fs::hard_link(repo.root.join("AGENTS.md"), &copy).unwrap();
    assert_eq!(
        repo.ok(&["ablate", "status", "--state-dir", repo.st()])["ablated"],
        true
    );
    repo.ok(&["restore", "--dry-run", "--state-dir", repo.st()]);
    assert!(!repo.root.join(".keel").exists());
    repo.put(".keel/config.yaml", "conflict");
    repo.fail(&["restore", "--state-dir", repo.st()]);
    assert_eq!(repo.read(".keel/config.yaml"), b"conflict");
    assert!(!repo.root.join(".agents/skills/keel-plan").exists());
    repo.ok(&["restore", "--force", "--state-dir", repo.st()]);
    assert_eq!(repo.read(".keel/config.yaml"), config);
    assert_eq!(repo.read("AGENTS.md"), before);
    assert_eq!(repo.read("keel.md"), guide);
    assert_eq!(fs::read(copy).unwrap(), after);
    assert_eq!(
        repo.ok(&["ablate", "status", "--state-dir", repo.st()])["ablated"],
        false
    );
}

#[test]
fn claude_ablation_strips_only_its_block_and_restore_checks_its_conflicts() {
    let repo = Repo::with_git();
    let created = repo.ok(&["init", "--claude", "--no-skills"]);
    assert!(
        created["created"]
            .as_array()
            .unwrap()
            .contains(&json!("CLAUDE.md"))
    );
    let generated = repo.read("CLAUDE.md");
    assert_eq!(generated, repo.read("AGENTS.md"));
    let report = repo.ok(&["ablate", "--state-dir", repo.st()]);
    assert!(
        report["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| { entry["relativePath"] == "CLAUDE.md" && entry["postSha256"].is_null() })
    );
    assert!(!repo.root.join("CLAUDE.md").exists());
    repo.ok(&["restore", "--state-dir", repo.st()]);
    assert_eq!(repo.read("CLAUDE.md"), generated);

    let block = String::from_utf8(generated).unwrap().replace('\n', "\r\n");
    let body = format!("Team\r\n{block}Tail without newline");
    repo.put("CLAUDE.md", &body);
    let preview = repo.ok(&["ablate", "--dry-run", "--state-dir", repo.st()]);
    assert_eq!(repo.read("CLAUDE.md"), body.as_bytes());
    let applied = repo.ok(&["ablate", "--state-dir", repo.st()]);
    assert_eq!(preview["entries"], applied["entries"]);
    assert_eq!(repo.read("CLAUDE.md"), b"Team\r\nTail without newline");
    let snapshot = Path::new(applied["snapshotDir"].as_str().unwrap());
    let backup = snapshot.join("files/CLAUDE.md");
    assert_eq!(fs::read(&backup).unwrap(), body.as_bytes());
    repo.put("CLAUDE.md", "edited after ablation");
    let out = repo.fail(&["restore", "--state-dir", repo.st()]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("CLAUDE.md"));
    assert_eq!(repo.read("CLAUDE.md"), b"edited after ablation");
    assert!(!repo.root.join(".keel").exists());
    fs::write(&backup, "corrupt copy").unwrap();
    let out = repo.fail(&["restore", "--force", "--state-dir", repo.st()]);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("Snapshot integrity check failed for CLAUDE.md")
    );
    assert!(!repo.root.join(".keel").exists());
    fs::write(backup, &body).unwrap();
    repo.ok(&["restore", "--force", "--state-dir", repo.st()]);
    assert_eq!(repo.read("CLAUDE.md"), body.as_bytes());
}

#[test]
fn malformed_migration_inputs_leave_all_conflicts_and_state_untouched() {
    let repo = Repo::with_git();
    repo.put(".cursorrules", "keep");
    for invalid in [
        "<!-- TRELLIS:START -->",
        "<!-- KEEL:START --><!-- TRELLIS:START --><!-- KEEL:END --><!-- TRELLIS:END -->",
    ] {
        repo.put("CLAUDE.md", invalid);
        repo.fail(&["migrate", "cleanup", "--state-dir", repo.st()]);
        assert_eq!(repo.read("CLAUDE.md"), invalid.as_bytes());
        assert_eq!(repo.read(".cursorrules"), b"keep");
        assert!(!repo.state.exists());
    }
    repo.put("CLAUDE.md", "regular");
    repo.put(".codex/hooks.json", "{trellis");
    repo.fail(&["migrate", "cleanup", "--state-dir", repo.st()]);
    assert!(!repo.state.exists());
    assert_eq!(repo.read(".cursorrules"), b"keep");
}

#[test]
fn snapshots_reject_linked_workspace_state_and_backup_paths_even_with_force() {
    let repo = Repo::with_git();
    let outside = repo.temp.path().join("outside");
    put(&outside.join("file"), "untouched");
    repo.put(".trellis/file", "saved");
    link_dir(&repo.root.join(".trellis/link"), &outside);
    repo.fail(&["migrate", "cleanup", "--state-dir", repo.st()]);
    assert!(!repo.state.exists());
    assert_eq!(repo.read(".trellis/file"), b"saved");
    #[cfg(windows)]
    fs::remove_dir(repo.root.join(".trellis/link")).unwrap();
    #[cfg(unix)]
    fs::remove_file(repo.root.join(".trellis/link")).unwrap();
    link_dir(&repo.temp.path().join("state-alias"), &outside);
    repo.fail(&[
        "migrate",
        "cleanup",
        "--state-dir",
        repo.temp.path().join("state-alias").to_str().unwrap(),
    ]);
    let applied = repo.ok(&["migrate", "cleanup", "--state-dir", repo.st()]);
    let store = Path::new(applied["snapshotDir"].as_str().unwrap());
    fs::rename(store.join("files/.trellis"), store.join("saved")).unwrap();
    link_dir(&store.join("files/.trellis"), &outside);
    repo.fail(&["migrate", "rollback", "--state-dir", repo.st(), "--force"]);
    assert!(!repo.root.join(".trellis").exists());
    assert_eq!(fs::read(outside.join("file")).unwrap(), b"untouched");
}

#[test]
fn doctor_reports_git_missing_from_path_as_a_health_error() {
    let repo = Repo::new();
    repo.ok(&["init"]);
    let out = Command::new(BIN)
        .arg("--root")
        .arg(&repo.root)
        .args(["doctor", "--json"])
        .env("PATH", &repo.home)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["errors"], json!(["git is unavailable on PATH"]));
}

#[cfg(unix)]
#[test]
fn snapshot_refuses_unrepresentable_filenames_instead_of_backup_under_an_alias() {
    #[cfg(not(target_os = "macos"))]
    use std::os::unix::ffi::OsStringExt;
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "version: 1\n");
    repo.put(".trellis/sub/name", "keep");
    #[allow(unused_mut)]
    let mut names = vec![std::ffi::OsString::from(r"sub\name")];
    #[cfg(not(target_os = "macos"))]
    names.push(std::ffi::OsString::from_vec(vec![255, b'x']));
    for name in names {
        let path = repo.root.join(".trellis").join(&name);
        put(&path, "separate");
        let error = repo.fail(&["migrate", "cleanup", "--state-dir", repo.st()]);
        let expected = if name.to_str().is_some() {
            "Cannot represent a backslash"
        } else {
            "Cannot snapshot a non-UTF-8 filename"
        };
        assert!(String::from_utf8_lossy(&error.stderr).contains(expected));
        assert!(!repo.state.exists());
        assert_eq!(repo.read(".trellis/sub/name"), b"keep");
        assert_eq!(fs::read(&path).unwrap(), b"separate");
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn context_rules_and_task_links_work_together_without_rewriting_spec() {
    let repo = Repo::with_git();
    repo.put(".keel/config.yaml", "version: 1\nrepos:\n  - {name: api, path: ../api}\n  - {name: missing, path: ../missing}\n");
    let api = repo.root.parent().unwrap().join("api");
    put(&api.join(".keel/config.yaml"), "version: 1");
    put(
        &api.join(".keel/rules/api-rule.md"),
        "---\nid: api-rule\nsummary: API guideline\n---\n\nRun the API checks.\n",
    );
    repo.put("src/entry.rs", "baseline");
    git(&repo.root, &["add", "src/entry.rs"]);
    revision(&repo.root, None, "fix: synthetic context hotspot");
    repo.put("src/entry.rs", "changed");
    put(
        &repo.home.join(".codex/sessions/context-fixture.jsonl"),
        format!(
            "{}\n",
            json!({"payload":{"role":"user","text":"Synthetic recent context","cwd":repo.root}})
        ),
    );
    repo.ok(&[
        "rules",
        "add",
        "entry-only",
        "--summary",
        "Entry checks",
        "--paths",
        "src/**",
        "--body",
        "Check the entry-point contract.",
    ]);
    let old_shape = repo.ok(&["rules", "match", "src/entry.rs"]);
    assert!(old_shape["matched"][0].get("body").is_none());
    let matches = repo.ok(&["rules", "match", "--body", "src/entry.rs"]);
    assert_eq!(
        matches["matched"][0]["body"],
        "Check the entry-point contract."
    );
    assert_eq!(
        repo.ok(&["rules", "show", "entry-only"])["body"],
        "Check the entry-point contract."
    );
    repo.fail(&["rules", "show", "entry"]);

    let task = repo.ok(&["task", "create", "Cold start fixture"]);
    let id = task["id"].as_str().unwrap();
    let spec = task["specFile"].as_str().unwrap();
    let before = repo.read(spec);
    let linked = repo.ok(&["task", "link", id, "--repo", "api", "--repo", "../api"]);
    assert_eq!(linked["repos"], json!(["api"]));
    assert_eq!(repo.read(spec), before);

    let single = repo.ok(&["context"]);
    assert_eq!(single["rootFallback"], false);
    assert!(
        single["changedFiles"]
            .as_array()
            .unwrap()
            .contains(&json!("src/entry.rs"))
    );
    assert_eq!(
        single["matchedRules"]["matched"][0]["body"],
        "Check the entry-point contract."
    );
    assert_eq!(single["openTasks"][0]["id"], id);
    assert!(
        single["recentSessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|session| {
                session["source"] == "codex"
                    && session["file"]
                        .as_str()
                        .is_some_and(|file| file.ends_with("context-fixture.jsonl"))
            })
    );
    assert_eq!(single["hotspots"][0]["file"], "src/entry.rs");

    let many = repo.ok(&[
        "context",
        "--linked",
        "--no-body",
        "--sessions",
        "0",
        "--hotspots",
        "0",
    ]);
    assert_eq!(many["changedFiles"].as_array().unwrap().len(), 2);
    assert_eq!(many["changedFiles"][1]["files"], json!([]));
    assert_eq!(
        many["matchedRules"]["projects"][1]["matched"][0]["id"],
        "api-rule"
    );
    assert!(
        many["matchedRules"]["projects"][1]["matched"][0]
            .get("body")
            .is_none()
    );
    assert_eq!(many["skippedRepos"], json!(["missing"]));
    repo.fail(&["context", "--base", "missing-ref"]);

    let unlinked = repo.ok(&["task", "unlink", id, "--repo", api.to_str().unwrap()]);
    assert!(unlinked.get("repos").is_none());
    assert_eq!(repo.read(spec), before);
}

#[test]
fn linked_cli_operates_on_arbitrary_repositories_and_skips_partial_checkouts() {
    let a = Repo::new();
    a.ok(&["init", "--no-detect"]);
    let b = a.temp.path().join("SDK");
    let c = a.temp.path().join("systems").join("worker");
    let gate = |name| {
        format!("version: 1\nverify:\n  gates:\n    - name: {name}\n      command: echo {name}\n")
    };
    a.put(
        ".keel/config.yaml",
        format!(
            "{}repos:\n  - {{name: shared, path: ../SDK}}\n  - {{name: absent, path: ../absent}}\n",
            gate("main")
        ),
    );
    put(
        &b.join(".keel/config.yaml"),
        format!(
            "{}repos: [{{name: downstream, path: ../systems/worker}}]\n",
            gate("sdk")
        ),
    );
    put(&c.join(".keel/config.yaml"), gate("worker"));
    for (root, rule) in [(&a.root, "app"), (&b, "library"), (&c, "worker")] {
        put(
            &root.join(format!(".keel/rules/{rule}.md")),
            format!(
                "---\nid: {rule}\nsummary: synthetic {rule}\npaths: [src/**]\n---\n\nSynthetic orchestrationless fixture.\n"
            ),
        );
    }
    let task = a.ok(&[
        "task",
        "create",
        "Cross repo",
        "--slug",
        "coordinated",
        "--repo",
        "shared",
        "--repo",
        "../systems/worker",
        "--repo",
        "../SDK",
    ]);
    assert_eq!(task["repos"], json!(["shared", "../systems/worker"]));
    let id = task["id"].as_str().unwrap();
    assert!(
        a.ok(&["task", "show", id])["spec"]
            .as_str()
            .unwrap()
            .contains("## Linked Repositories")
    );
    let report = a.ok(&["verify", "--task", id, "--linked"]);
    assert_eq!(report["passed"], true);
    assert_eq!(report["repos"].as_array().unwrap().len(), 3);
    assert_eq!(report["repos"][1]["name"], "shared");
    assert_eq!(report["repos"][2]["gates"][0]["name"], "worker");
    assert_eq!(report["skippedRepos"], json!(["absent"]));
    assert_eq!(
        a.ok(&["verify", "--linked"])["repos"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        a.ok(&["doctor"])["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().is_some_and(|w| w.contains("absent")))
    );
    a.fail(&["verify", "--repo", "absent"]);
    let profile = |path: &Path| {
        let mut command = Command::new(BIN);
        command
            .current_dir(path)
            .env("HOME", &a.home)
            .env("USERPROFILE", &a.home)
            .env("KEEL_CEILING_DIRS", a.temp.path())
            .arg("--json");
        command
    };
    let qualified = |root: &Path| {
        let result = profile(root)
            .args(["task", "create", "Synthetic B/C", "--slug", "ambiguous"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let remote = qualified(&b);
    assert_eq!(qualified(&c)["id"], remote["id"]);
    let remote_id = remote["id"].as_str().unwrap();
    assert!(
        String::from_utf8_lossy(
            &a.fail(&[
                "task",
                "show",
                remote_id,
                "--linked",
                "--repo",
                "../systems/worker"
            ])
            .stderr
        )
        .contains("Ambiguous task")
    );
    let shown = a.ok(&["task", "show", &format!("shared:{remote_id}")]);
    assert_eq!(shown["repo"], "shared");
    assert!(shown["root"].as_str().unwrap().ends_with("/SDK"));
    let listed = a.ok(&["task", "list", "--linked", "--repo", "../systems/worker"]);
    assert_eq!(listed.as_array().unwrap().len(), 3);
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["repo"].is_string() && item["root"].is_string())
    );
    let paths = [
        a.root.join("src/app.rs"),
        b.join("src/library.rs"),
        c.join("src/worker.rs"),
    ];
    let grouped = profile(a.temp.path())
        .args(["rules", "match"])
        .args(&paths)
        .output()
        .unwrap();
    assert!(
        grouped.status.success(),
        "{}",
        String::from_utf8_lossy(&grouped.stderr)
    );
    let value: Value = serde_json::from_slice(&grouped.stdout).unwrap();
    assert_eq!(value["projects"].as_array().unwrap().len(), 3);
    assert_eq!(value["projects"][0]["matched"][0]["id"], "app");
    assert_eq!(value["projects"][1]["targets"], json!(["src/library.rs"]));
    assert_eq!(value["projects"][2]["matched"][0]["id"], "worker");
    a.fail(&["rules", "match", paths[1].to_str().unwrap()]);
    let adhoc = profile(a.temp.path())
        .args(["verify", "--repo", "SDK", "--repo", "systems/worker"])
        .output()
        .unwrap();
    assert!(
        adhoc.status.success(),
        "{}",
        String::from_utf8_lossy(&adhoc.stderr)
    );
    let adhoc: Value = serde_json::from_slice(&adhoc.stdout).unwrap();
    assert_eq!(adhoc["repos"].as_array().unwrap().len(), 2);
    assert_eq!(adhoc["repos"][1]["gates"][0]["name"], "worker");
    for (root, path) in [
        (&a.root, "src/app.rs"),
        (&b, "src/library.rs"),
        (&c, "src/worker.rs"),
    ] {
        git(root, &["init", "--quiet"]);
        put(&root.join(path), "synthetic changed file");
    }
    let git_result = a.ok(&[
        "rules",
        "match",
        "--git",
        "--linked",
        "--repo",
        "../systems/worker",
    ]);
    assert_eq!(git_result["projects"].as_array().unwrap().len(), 3);
    assert_eq!(git_result["skippedRepos"], json!(["absent"]));
    for (index, rule) in ["app", "worker", "library"].into_iter().enumerate() {
        assert_eq!(git_result["projects"][index]["matched"][0]["id"], rule);
    }
}

#[cfg(unix)]
#[test]
fn rollback_restores_original_unix_permissions_and_empty_directories() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new();
    repo.put(".keel/config.yaml", "version: 1\n");
    repo.put(".trellis/run", "exec");
    let dir = repo.root.join(".trellis/empty");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o711)).unwrap();
    fs::set_permissions(
        repo.root.join(".trellis/run"),
        fs::Permissions::from_mode(0o751),
    )
    .unwrap();
    repo.ok(&["migrate", "cleanup", "--state-dir", repo.st()]);
    repo.ok(&["migrate", "rollback", "--state-dir", repo.st()]);
    assert_eq!(
        fs::metadata(dir).unwrap().permissions().mode() & 0o777,
        0o711
    );
    assert_eq!(
        fs::metadata(repo.root.join(".trellis/run"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o751
    );
}

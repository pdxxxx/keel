use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

const SETTINGS: &str = ".claude/settings.json";
const LOCAL: &str = ".claude/settings.local.json";
const COMPACT: &str = "keel hook emit --host claude --compact";
const INSTALL: &[&str] = &["hook", "install", "--host", "claude", "--compact"];
const STATUS: &[&str] = &["hook", "status", "--host", "claude", "--compact"];
const REMOVE: &[&str] = &["hook", "uninstall", "--host", "claude", "--compact"];
const CODEX: &str = ".codex/hooks.json";
const CODEX_INSTALL: &[&str] = &["hook", "install", "--host", "codex", "--compact"];
const CODEX_STATUS: &[&str] = &["hook", "status", "--host", "codex", "--compact"];
const CODEX_REMOVE: &[&str] = &["hook", "uninstall", "--host", "codex", "--compact"];

struct Fixture {
    temp: TempDir,
    project: PathBuf,
    home: PathBuf,
}

fn put(path: &Path, contents: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let base = dunce::canonicalize(temp.path()).unwrap();
        #[cfg(not(windows))]
        let base = fs::canonicalize(temp.path()).unwrap();
        let project = base.join("synthetic project 文");
        let home = base.join("home");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&home).unwrap();
        Self {
            temp,
            project,
            home,
        }
    }

    fn marked() -> Self {
        let fixture = Self::new();
        put(
            &fixture.project.join(".keel/config.yaml"),
            "version: 1\nhooks: {repoSignals: false}\n",
        );
        fixture
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command
            .current_dir(&self.project)
            .arg("--json")
            .env("USERPROFILE", &self.home)
            .env("HOME", &self.home)
            .env("APPDATA", self.home.join("appdata"))
            .env("LOCALAPPDATA", self.home.join("local"))
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("KEEL_CEILING_DIRS", self.temp.path())
            .env_remove("KEEL_CONTEXT_URL")
            .env_remove("KEEL_CONTEXT_KEY")
            .env_remove("KEEL_CONTEXT_CONFIG")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_PROJECT_DIR");
        command
    }

    fn ok(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn fail(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert!(!output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn dispatch(&self, payload: Value) -> Value {
        wire(self.command(), "claude", payload.to_string().as_bytes())
    }

    fn codex_request(&self, command: &str) -> Value {
        json!({
            "hook_event_name":"PreToolUse", "tool_name":"Bash", "tool_input":{"command":command},
            "cwd":self.project, "session_id":"synthetic", "turn_id":"turn", "tool_use_id":"call",
            "model":"fixture", "transcript_path":null, "permission_mode":"default"
        })
    }

    fn codex(&self, request: Value) -> Value {
        wire(self.command(), "codex", request.to_string().as_bytes())
    }

    fn settings(&self) -> Value {
        serde_json::from_slice(&fs::read(self.project.join(SETTINGS)).unwrap()).unwrap()
    }

    fn snapshot(&self) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        walkdir::WalkDir::new(self.temp.path())
            .sort_by_file_name()
            .into_iter()
            .map(|entry| {
                let path = entry.unwrap().into_path();
                let contents = path.is_file().then(|| fs::read(&path).unwrap());
                (path, contents)
            })
            .collect()
    }
}

fn payload(command: &str) -> Value {
    json!({
        "session_id":"synthetic", "transcript_path":"not-read", "cwd":"not-a-settings-root",
        "permission_mode":"default", "hook_event_name":"PreToolUse", "tool_use_id":"fixture",
        "tool_name":"Bash", "tool_input":{"command": command}
    })
}

fn wire(mut command: Command, host: &str, bytes: &[u8]) -> Value {
    let mut child = command
        .args(["hook", "emit", "--host", host, "--compact"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(bytes) {
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn claude_proposes_exact_argv_and_preserves_supported_input_without_execution_or_io_side_effects() {
    let fixture = Fixture::marked();
    fixture.ok(INSTALL);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let before = fixture.snapshot();
    for original in [
        "git status",
        "cargo test",
        "cargo test --locked",
        "cargo build --workspace",
        "cargo check --all-targets",
    ] {
        let mut request = payload(original);
        request["tool_input"] = json!({
            "command": original, "description":"Check 文", "timeout":90000,
            "run_in_background":false, "dangerouslyDisableSandbox":false
        });
        let mut expected = request["tool_input"].clone();
        expected["command"] = json!(format!("keel run --compact -- {original}"));
        let mut command = fixture.command();
        command
            .arg("-C")
            .arg(fixture.project.join("missing-root"))
            .env("GIT_TRACE", fixture.home.join("unexpected-git"))
            .env(
                "KEEL_CONTEXT_URL",
                format!("http://{}", listener.local_addr().unwrap()),
            )
            .env("KEEL_CONTEXT_KEY", "synthetic-only");
        assert_eq!(
            wire(command, "claude", request.to_string().as_bytes()),
            json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":expected}})
        );
    }
    assert_eq!(before, fixture.snapshot());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn shell_syntax_wrappers_privilege_and_machine_or_interactive_commands_pass_through() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    for original in [
        "",
        "git",
        " git status",
        "git status ",
        "git  status",
        "git\tstatus",
        "git status\n",
        "git status\r\nwhoami",
        "git status && whoami",
        "git status; whoami",
        "git status || whoami",
        "git status &",
        "git status | cat",
        "git status > x",
        "git status 2>&1",
        "git status <x",
        "git status # comment",
        "git $(echo status)",
        "git `echo status`",
        "git 'status'",
        "\"git\" status",
        "git sta\\tus",
        "git $what",
        "git status\u{0000}",
        "git\u{00a0}status",
        "git status *",
        "git status --porcelain=v1",
        "git status -z",
        "git diff",
        "git log",
        "git add -p",
        "git commit",
        "git st",
        "cargo test --message-format=json",
        "cargo test -- --format json",
        "cargo test --help",
        "cargo run",
        "cargo +nightly test",
        "npm test",
        "python",
        "rg --json pattern",
        "ls",
        "cd",
        "Get-ChildItem",
        "command git status",
        "env git status",
        "CI=true cargo test",
        "sudo git status",
        "doas git status",
        "pwsh -c git status",
        "bash -c 'git status'",
        "rtk git status",
        "rtk bypass git status",
        "RTK.EXE git status",
        "keel hook emit",
        "keel run -- git status",
        "keel run --compact -- git status",
        "keel run --full -- git status",
        "./git status",
        "/bin/git status",
        "C:\\tools\\git.exe status",
        "git.exe status",
    ] {
        assert_eq!(
            fixture.dispatch(payload(original)),
            json!({}),
            "{original:?}"
        );
        if !matches!(original, "git diff" | "git log") && (cfg!(windows) || original != "npm test")
        {
            assert_eq!(
                fixture.codex(fixture.codex_request(original)),
                json!({}),
                "{original:?}"
            );
        }
    }
}

#[test]
fn invalid_ambiguous_or_oversized_requests_are_empty_successes() {
    let fixture = Fixture::marked();
    for bytes in [
        b"".as_slice(), b"\xff", b"null", b"[]", b"{}", b"{", b"true",
        br#"{"tool_name":"Bash","tool_input":{"command":"git status"}}"#,
        br#"{"hook_event_name":"PreToolUse","permission_mode":"default","tool_name":"Bash","tool_input":{"command":"id","command":"git status"}}"#,
    ] {
        assert_eq!(wire(fixture.command(), "claude", bytes), json!({}));
    }
    let original = payload("git status");
    for suffix in ["{}".to_owned(), " ".repeat(65536)] {
        let bytes = format!("{original}{suffix}");
        assert_eq!(
            wire(fixture.command(), "claude", bytes.as_bytes()),
            json!({})
        );
    }
    for (field, value) in [
        ("tool_name", json!("PowerShell")),
        ("tool_name", json!("Write")),
        ("hook_event_name", json!("PostToolUse")),
        ("permission_mode", json!("bypassPermissions")),
        ("permission_mode", json!("plan")),
        ("permission_mode", json!("acceptEdits")),
        ("permission_mode", Value::Null),
        ("permissionDecision", json!("allow")),
        ("tool_input", Value::Null),
        ("tool_input", json!(["git", "status"])),
    ] {
        let mut request = original.clone();
        request[field] = value;
        assert_eq!(fixture.dispatch(request), json!({}), "{field}");
    }
    for (field, value) in [
        ("command", json!(false)),
        ("dangerouslyDisableSandbox", json!(true)),
        ("run_in_background", json!(true)),
        ("timeout", json!(-1)),
        ("timeout", Value::Null),
        ("description", json!("x".repeat(16384))),
        ("description", json!(12)),
        ("permission", json!("allow")),
        ("sandbox_permissions", json!("require_escalated")),
        ("env", json!({})),
        ("args", json!([";echo"])),
    ] {
        let mut request = original.clone();
        request["tool_input"][field] = value;
        assert_eq!(fixture.dispatch(request), json!({}), "{field}");
    }
}

#[test]
fn an_incomplete_unclosed_pipe_never_blocks_the_host() {
    let fixture = Fixture::new();
    let mut child = fixture
        .command()
        .args(["hook", "emit", "--host", "claude", "--compact"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(b"{").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            drop(pipe);
            child.wait().unwrap();
            panic!("compact hook waited for EOF");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success() && output.stderr.is_empty());
    assert_eq!(output.stdout, b"{}\n");
}

#[test]
fn unsupported_hosts_never_install_or_make_permission_decisions() {
    let fixture = Fixture::marked();
    let before = fixture.snapshot();
    for host in ["all", "gemini", "cursor"] {
        for action in ["install", "uninstall"] {
            let error = fixture.fail(&["hook", action, "--host", host, "--compact"]);
            assert!(
                error.to_ascii_lowercase().contains("unsupported"),
                "{error}"
            );
        }
    }
    assert_eq!(before, fixture.snapshot());
}

#[test]
fn codex_requires_a_separate_registration_and_only_pairs_allow_with_an_exact_rewrite() {
    let fixture = Fixture::new();
    fixture.ok(&["init"]);
    fixture.ok(&["update"]);
    let path = fixture.project.join(CODEX);
    assert!(!path.exists());
    let foreign = json!({"hooks":{
        "PreToolUse":[{"hooks":[{"type":"command","command":"existing-audit"}]}],
        "PermissionRequest":[{"hooks":[{"type":"command","command":"existing-review"}]}]
    }});
    put(&path, foreign.to_string());
    fixture.ok(&["hook", "install", "--target", "all"]);
    let original = fs::read(&path).unwrap();
    let request = fixture.codex_request("git status");
    assert_eq!(fixture.codex(request.clone()), json!({}));
    let before = fixture.snapshot();
    let preview = fixture.ok(&[CODEX_INSTALL, &["--dry-run"]].concat());
    assert_eq!(preview["updated"], json!([CODEX]));
    assert_eq!(preview["targets"][0]["installed"], false);
    assert_eq!(before, fixture.snapshot());
    fixture.ok(CODEX_INSTALL);
    assert_eq!(fixture.ok(CODEX_INSTALL)["skipped"], json!([CODEX]));
    assert_eq!(fixture.ok(CODEX_STATUS)["targets"][0]["installed"], true);
    let settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        settings["hooks"]["PreToolUse"][1],
        json!({"matcher":"^Bash$","hooks":[{"type":"command","command":"keel hook emit --host codex --compact"}]})
    );
    assert_eq!(
        settings["hooks"]["PermissionRequest"],
        foreign["hooks"]["PermissionRequest"]
    );
    assert_eq!(
        fixture.ok(&["doctor"])["hooks"].as_array().unwrap().len(),
        5
    );
    let before = fixture.snapshot();
    for original in [
        "git status",
        "cargo test",
        "cargo test --locked",
        "cargo build --workspace",
        "cargo check --all-targets",
    ] {
        let mut input = fixture.codex_request(original);
        let expected = json!({"hookSpecificOutput":{
            "hookEventName":"PreToolUse","permissionDecision":"allow",
            "updatedInput":{"command":format!("keel run --compact -- {original}")}
        }});
        assert_eq!(fixture.codex(input.clone()), expected);
        input["permission_mode"] = json!("bypassPermissions");
        input["agent_id"] = json!("fixture");
        input["transcript_path"] = json!("not-read");
        input["tool_target_is_remote"] = json!(false);
        assert_eq!(fixture.codex(input), expected);
    }
    fixture.ok(&[CODEX_REMOVE, &["--dry-run"]].concat());
    assert_eq!(before, fixture.snapshot());
    fixture.ok(CODEX_REMOVE);
    assert_eq!(fixture.codex(request), json!({}));
    assert_eq!(fs::read(&path).unwrap(), original);
    fixture.ok(CODEX_INSTALL);
    fixture.ok(&["hook", "uninstall", "--host", "all"]);
    assert_eq!(fixture.ok(CODEX_STATUS)["targets"][0]["installed"], true);
    fixture.ok(CODEX_REMOVE);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
        foreign
    );
}

#[test]
fn codex_developer_commands_are_parsed_not_prefix_matched() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    for command in [
        "git diff",
        "git --no-pager diff --cached -- src/lib.rs",
        "git log -n 12",
        "git show HEAD",
        "git grep -n needle src",
        "cargo test --locked -p crate_name --test api -- --test-threads=1",
        "cargo clippy --all-targets --all-features -- -D warnings",
        "cargo check --workspace -j 2",
        "cargo fmt --all --check",
        "pytest -q tests/test_api.py::test_ok",
        "python3 -m pytest -vv -k token",
        "python -m unittest discover -v",
        "node --test npm/test.mjs",
        "rg -n \"needle\" src",
        "rg -n 'read|write' -g '*.rs' src",
        "rg -F -n 搜索 src",
        "go test -v ./...",
        "go build ./...",
        "bun test",
        "deno test",
        "go vet ./...",
        "dotnet build App.sln --no-restore",
        "dotnet test -c Release --no-build",
        "ruff check src",
        "mypy src",
        #[cfg(not(windows))]
        "npm run build",
    ] {
        let reply = fixture.codex(fixture.codex_request(command));
        assert_eq!(
            reply["hookSpecificOutput"]["updatedInput"]["command"],
            format!("keel run --compact -- {command}")
        );
        assert_eq!(fixture.dispatch(payload(command)), json!({}));
    }
    for command in [
        "git diff --output=bad",
        "git log --exec=x",
        "git grep -n --open-files-in-pager needle",
        "cargo test --config other.toml",
        "cargo check -p ../other",
        "cargo fmt --all",
        "cargo test -- --json",
        "pytest -p plugin",
        "node --test --watch",
        "rg --pre other needle",
        "rg -n \"$(whoami)\" src",
        "go test -exec other",
        "dotnet build @args",
        "ruff check --fix src",
        "npm run deploy",
        "go test ./...;whoami",
    ] {
        assert_eq!(
            fixture.codex(fixture.codex_request(command)),
            json!({}),
            "{command}"
        );
    }
}

#[test]
fn codex_never_answers_approval_requests_or_ambiguous_inputs() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    let before = fixture.snapshot();
    let original = fixture.codex_request("git status");
    for (field, value) in [
        ("hook_event_name", json!("PermissionRequest")),
        ("hook_event_name", json!("PostToolUse")),
        ("tool_name", json!("PowerShell")),
        ("tool_name", json!("apply_patch")),
        ("tool_name", json!("mcp__demo__Bash")),
        ("tool_target_is_remote", json!(true)),
        ("review_only", json!(true)),
        ("permission_mode", json!("plan")),
        ("permissionDecision", json!("allow")),
        ("cwd", json!(fixture.home)),
        ("turn_id", Value::Null),
        (
            "tool_input",
            json!({"command":"git status","sandbox_permissions":"require_escalated"}),
        ),
        ("tool_input", json!({"command":"git status","timeout":100})),
        ("tool_input", json!({"command":["git","status"]})),
    ] {
        let mut request = original.clone();
        request[field] = value;
        assert_eq!(fixture.codex(request), json!({}), "{field}");
    }
    let duplicate = original
        .to_string()
        .replace("\"command\":", "\"command\":\"other\", \"command\":");
    for bytes in [duplicate, format!("{original}{}", " ".repeat(65536))] {
        assert_eq!(
            wire(fixture.command(), "codex", bytes.as_bytes()),
            json!({})
        );
    }
    assert_eq!(before, fixture.snapshot());
}

#[test]
fn codex_checks_both_scopes_rtk_and_redirected_settings_without_blocking_rollback() {
    let fixture = Fixture::marked();
    let global = [CODEX_INSTALL, &["--global"]].concat();
    fixture.ok(&global);
    let request = fixture.codex_request("git status");
    assert_ne!(fixture.codex(request.clone()), json!({}));
    assert!(fixture.fail(CODEX_INSTALL).contains("already installed"));
    let path = fixture.project.join(CODEX);
    put(&path, rtk("rtk rewrite").to_string());
    let before = fixture.snapshot();
    assert!(fixture.fail(&global).contains("RTK"));
    assert_eq!(fixture.codex(request.clone()), json!({}));
    assert_eq!(before, fixture.snapshot());
    fixture.ok(&[CODEX_REMOVE, &["--global"]].concat());
    assert!(!fixture.home.join(CODEX).exists());
    put(&path, "{}");
    let user = fixture.home.join(".codex/config.toml");
    put(&user, "[[hooks.PreToolUse]]\ncommand = 'rtk rewrite'");
    assert!(fixture.fail(CODEX_INSTALL).contains("RTK"));
    put(&user, "");
    fixture.ok(CODEX_INSTALL);
    let before = fixture.snapshot();
    for args in [CODEX_INSTALL, CODEX_REMOVE, &global] {
        let result = fixture
            .command()
            .env("CODEX_HOME", fixture.project.join(".codex"))
            .args(args)
            .output()
            .unwrap();
        assert!(!result.status.success());
    }
    assert_eq!(before, fixture.snapshot());
    put(&fixture.home.join(CODEX), "{");
    assert_eq!(fixture.codex(request), json!({}));
    fixture.ok(CODEX_REMOVE);
}

#[test]
fn reminders_and_compact_have_independent_reversible_lifecycles() {
    let fixture = Fixture::new();
    fixture.ok(&["init"]);
    fixture.ok(&["update"]);
    assert!(!fixture.project.join(SETTINGS).exists());
    let foreign = json!({
        "theme":"dark", "permissions":{"deny":["Read(.env)"]},
        "hooks":{"PreToolUse":[{"matcher":"^Bash$","hooks":[
            {"type":"command","command":format!("echo {COMPACT}")},
            {"type":"command","command":format!("{COMPACT} && log")},
            {"type":"custom","command":COMPACT,"args":["do-not-touch"]}
        ]}],"Stop":[]}
    });
    put(&fixture.project.join(SETTINGS), foreign.to_string());
    fixture.ok(&["hook", "install", "--target", "all"]);
    assert_eq!(fixture.ok(STATUS)["targets"][0]["installed"], false);
    let reminder = || -> Output {
        fixture
            .command()
            .args(["hook", "emit", "--host", "claude"])
            .output()
            .unwrap()
    };
    let original = reminder();
    assert!(original.status.success() && original.stderr.is_empty());
    let before = fixture.snapshot();
    let preview = fixture.ok(&[INSTALL, &["--dry-run"]].concat());
    assert_eq!(preview["updated"], json!([SETTINGS]));
    assert_eq!(preview["targets"][0]["installed"], false);
    assert_eq!(before, fixture.snapshot());
    let installed = fixture.ok(INSTALL);
    let targets = &installed["targets"];
    assert_eq!(targets[0]["installed"], true);
    assert_eq!(targets[0]["event"], "PreToolUse");
    assert_eq!(targets[0]["command"], COMPACT);
    let all = fixture.ok(&["hook", "status", "--compact"]);
    assert_eq!(all["targets"][0], targets[0]);
    assert_eq!(all["targets"][1]["host"], "codex");
    assert_eq!(all["targets"][1]["installed"], false);
    assert_eq!(fixture.ok(INSTALL)["skipped"], json!([SETTINGS]));
    assert_eq!(
        fixture.ok(&["doctor"])["hooks"].as_array().unwrap().len(),
        5
    );
    assert_eq!(
        fixture.settings()["hooks"]["PreToolUse"][1],
        json!({"matcher":"^Bash$","hooks":[{"type":"command","command":COMPACT}]})
    );
    assert_eq!(reminder().stdout, original.stdout);
    let before = fixture.snapshot();
    fixture.ok(&[REMOVE, &["--dry-run"]].concat());
    assert_eq!(before, fixture.snapshot());
    fixture.ok(REMOVE);
    assert_eq!(
        fixture.ok(&["hook", "status", "--host", "claude"])["targets"][0]["installed"],
        true
    );
    fixture.ok(INSTALL);
    fixture.ok(&["hook", "uninstall", "--target", "all"]);
    assert_eq!(fixture.ok(STATUS)["targets"][0]["installed"], true);
    fixture.ok(REMOVE);
    assert_eq!(fixture.ok(REMOVE)["skipped"], json!([SETTINGS]));
    assert_eq!(fixture.settings(), foreign);
}

fn rtk(command: &str) -> Value {
    json!({"hooks":{"PreToolUse":[{"matcher":"^(Bash|Edit)$","hooks":[
        {"type":"command","command":command}
    ]}]}})
}

#[test]
fn rtk_install_conflicts_cover_local_project_and_user_settings_without_any_writes() {
    for (user, file, data) in [
        (false, SETTINGS, rtk("rtk rewrite")),
        (
            false,
            LOCAL,
            rtk("sh \"$HOME/.claude/hooks/rtk-rewrite.sh\""),
        ),
        (
            true,
            SETTINGS,
            rtk("\"C:\\Program Files\\RTK.exe\" rewrite"),
        ),
        (
            true,
            SETTINGS,
            json!({"enabledPlugins":{"rtk@fixture":true}}),
        ),
    ] {
        let fixture = Fixture::marked();
        let root = if user {
            &fixture.home
        } else {
            &fixture.project
        };
        put(&root.join(file), data.to_string());
        let before = fixture.snapshot();
        for flags in [vec![], vec!["--dry-run"], vec!["--global"]] {
            let error = fixture.fail(&[INSTALL, &flags].concat());
            assert!(error.contains("RTK"), "{error}");
        }
        assert!(fixture.ok(STATUS)["notes"].to_string().contains("RTK"));
        assert_eq!(fixture.dispatch(payload("git status")), json!({}));
        assert_eq!(before, fixture.snapshot());
    }
}

#[test]
fn redirected_user_settings_are_checked_but_never_edited() {
    let fixture = Fixture::marked();
    let alternate = fixture.home.join("alternate");
    put(
        &alternate.join("settings.json"),
        rtk("rtk rewrite").to_string(),
    );
    let before = fixture.snapshot();
    for args in [INSTALL.to_vec(), [INSTALL, &["--global"]].concat()] {
        let output = fixture
            .command()
            .env("CLAUDE_CONFIG_DIR", &alternate)
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
    }
    let mut command = fixture.command();
    command.env("CLAUDE_CONFIG_DIR", alternate);
    let request = payload("git status").to_string();
    assert_eq!(wire(command, "claude", request.as_bytes()), json!({}));
    let overlapping = fixture
        .command()
        .env("CLAUDE_CONFIG_DIR", fixture.project.join(".claude"))
        .args(INSTALL)
        .output()
        .unwrap();
    assert!(!overlapping.status.success());
    assert_eq!(before, fixture.snapshot());
}

#[test]
fn redirected_settings_are_never_project_edits_or_snapshot_targets() {
    let fixture = Fixture::marked();
    fs::create_dir(fixture.project.join(".git")).unwrap();
    fixture.ok(INSTALL);
    fixture.ok(&["hook", "install", "--host", "claude"]);
    let mut settings = fixture.settings();
    settings["hooks"]["Stop"] = json!([{"command":"trellis legacy"},{"command":"keep"}]);
    let path = fixture.project.join(SETTINGS);
    let original = format!("  {settings}\r\n");
    put(&path, &original);
    let state = fixture.home.join("state");
    let state = state.to_str().unwrap();
    let redirected = |args: &[&str]| {
        fixture
            .command()
            .env("CLAUDE_CONFIG_DIR", fixture.project.join(".claude"))
            .args(args)
            .output()
            .unwrap()
    };
    for action in ["install", "uninstall"] {
        for extra in [vec![], vec!["--compact"], vec!["--global"]] {
            let mut args = vec!["hook", action, "--host", "claude"];
            args.extend(extra);
            assert!(!redirected(&args).status.success());
            args.push("--dry-run");
            assert!(!redirected(&args).status.success());
        }
    }
    for action in ["ablate", "migrate"] {
        let mut args = vec![action];
        if action == "migrate" {
            args.push("cleanup");
        }
        args.extend(["--state-dir", state]);
        for flags in [&["--dry-run"][..], &[]] {
            let result = redirected(&[args.as_slice(), flags].concat());
            assert!(result.status.success(), "{result:?}");
            assert!(!String::from_utf8_lossy(&result.stdout).contains(SETTINGS));
            assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        }
        if action == "ablate" {
            fixture.ok(&["restore", "--state-dir", state]);
        }
    }
    for (action, undo) in [
        (vec!["ablate"], vec!["restore"]),
        (vec!["migrate", "cleanup"], vec!["migrate", "rollback"]),
    ] {
        let state_args = ["--state-dir", state];
        fixture.ok(&[action.as_slice(), &state_args].concat());
        let prior = fs::read(&path).unwrap();
        let restore = [undo.as_slice(), &state_args].concat();
        for flag in ["--dry-run", "--force"] {
            let result = redirected(&[restore.as_slice(), &[flag]].concat());
            assert!(!result.status.success());
            assert!(String::from_utf8_lossy(&result.stderr).contains("user settings"));
            assert_eq!(fs::read(&path).unwrap(), prior);
            if undo[0] == "restore" {
                assert!(!fixture.project.join(".keel/config.yaml").exists());
            }
        }
        fixture.ok(&restore);
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    }
}

#[test]
fn later_rtk_or_shell_policy_disables_rewrite_but_does_not_prevent_rollback() {
    let fixture = Fixture::marked();
    let foreign = json!({"hooks":{"PreToolUse":[{"matcher":"Write","hooks":[{"command":"rtk other"}]}],
        "Stop":[{"command":"rtk report"}]}});
    put(&fixture.project.join(SETTINGS), foreign.to_string());
    fixture.ok(INSTALL);
    assert_ne!(fixture.dispatch(payload("git status")), json!({}));
    for kind in ["allow", "ask", "deny"] {
        put(
            &fixture.project.join(LOCAL),
            json!({"permissions":{kind:["Bash(git *)"]}}).to_string(),
        );
        assert_eq!(fixture.dispatch(payload("git status")), json!({}));
    }
    for policy in [
        json!({"sandbox":{"enabled":true}}),
        json!({"permissions":{"defaultMode":"acceptEdits"}}),
        json!({"disableAllHooks":true}),
    ] {
        put(&fixture.project.join(LOCAL), policy.to_string());
        assert_eq!(fixture.dispatch(payload("git status")), json!({}));
    }
    let other = rtk("rtk rewrite").to_string();
    put(&fixture.project.join(LOCAL), &other);
    let mut command = fixture.command();
    command
        .current_dir(&fixture.home)
        .env("CLAUDE_PROJECT_DIR", &fixture.project);
    let request = payload("git status").to_string();
    assert_eq!(wire(command, "claude", request.as_bytes()), json!({}));
    fixture.ok(REMOVE);
    assert_eq!(fixture.settings(), foreign);
    assert_eq!(
        fs::read_to_string(fixture.project.join(LOCAL)).unwrap(),
        other
    );
}

#[test]
fn compact_edits_obey_root_and_home_fences() {
    let fixture = Fixture::new();
    put(&fixture.project.join(".keel/stray"), "orphan");
    put(&fixture.home.join(".keel/config.yaml"), "version: 1");
    fixture.fail(INSTALL);
    assert!(!fixture.project.join(SETTINGS).exists());
    let local_home = fixture
        .command()
        .arg("-C")
        .arg(&fixture.home)
        .args(INSTALL)
        .output()
        .unwrap();
    assert!(!local_home.status.success());
    assert!(!fixture.home.join(SETTINGS).exists());
    fixture.ok(&[INSTALL, &["--global"]].concat());
    assert!(fixture.home.join(SETTINGS).is_file());
    assert_eq!(fixture.ok(STATUS)["targets"][0]["installed"], false);
    assert_eq!(
        fixture.ok(&[STATUS, &["--global"]].concat())["targets"][0]["installed"],
        true
    );
    fixture.ok(&[REMOVE, &["--global"]].concat());
    assert!(!fixture.home.join(SETTINGS).exists());
}

#[test]
fn corrupt_or_ambiguous_settings_are_never_overwritten_or_echoed() {
    let fixture = Fixture::marked();
    for text in [
        r#"{"secret":"private-value","#,
        r#"{"hooks":{"PreToolUse":{} },"secret":"private-value"}"#,
        r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":null}]}}"#,
        r#"{"hooks":{"PreToolUse":[{"command":"rtk rewrite"}]},"hooks":{}}"#,
        r#"{"hooks":{},"permissions":{"deny":["Bash(*)"],"deny":[]}}"#,
    ] {
        put(&fixture.project.join(SETTINGS), text);
        let before = fixture.snapshot();
        assert!(!fixture.fail(INSTALL).contains("private-value"));
        assert_eq!(fixture.dispatch(payload("git status")), json!({}));
        assert_eq!(before, fixture.snapshot());
    }
    put(&fixture.project.join(SETTINGS), "{}");
    put(&fixture.home.join(SETTINGS), "{");
    let before = fixture.snapshot();
    fixture.fail(INSTALL);
    assert_eq!(before, fixture.snapshot());
}

#[test]
fn duplicate_keys_cannot_hide_foreign_entries_during_migration_or_ablation() {
    let fixture = Fixture::marked();
    let state = fixture.home.join("state");
    let state = state.to_str().unwrap();
    put(
        &fixture.project.join(SETTINGS),
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"command":"rtk rewrite"}]}]},"hooks":{"Stop":[{"command":"trellis legacy"}]}}"#,
    );
    let before = fixture.snapshot();
    fixture.fail(&["migrate", "cleanup", "--state-dir", state]);
    fixture.fail(&["ablate", "--state-dir", state]);
    assert_eq!(fixture.snapshot(), before);
}

#[test]
fn compact_repair_keeps_foreign_groups_and_does_not_widen_the_matcher() {
    let fixture = Fixture::marked();
    let entry = json!({"type":"command","command":COMPACT});
    let foreign = json!({"type":"command","command":"other hook"});
    let original = json!({"hooks":{
        "PreToolUse":[
            {"matcher":"Bash|Write","hooks":[foreign,entry]},
            {"matcher":"^Bash$","hooks":[entry,entry]}
        ],
        "Stop":[{"hooks":[entry]}]
    }});
    put(&fixture.project.join(SETTINGS), original.to_string());
    fixture.fail(STATUS);
    fixture.ok(INSTALL);
    assert_eq!(
        fixture.settings(),
        json!({"hooks":{"PreToolUse":[
            {"matcher":"Bash|Write","hooks":[foreign]},
            {"matcher":"^Bash$","hooks":[entry]}
        ]}})
    );
    fixture.ok(REMOVE);
    assert_eq!(
        fixture.settings(),
        json!({"hooks":{"PreToolUse":[{"matcher":"Bash|Write","hooks":[foreign]}]}})
    );
}

#[test]
fn migration_preserves_compact_and_ablation_restores_exact_bytes_only_after_conflict_checks() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.project.join(".git")).unwrap();
    fixture.ok(&["init"]);
    fixture.ok(CODEX_INSTALL);
    let codex = fixture.project.join(CODEX);
    let codex_bytes = fs::read(&codex).unwrap();
    fixture.ok(INSTALL);
    fixture.ok(&["hook", "install", "--target", "claude"]);
    let mut settings = fixture.settings();
    settings["hooks"]["PreToolUse"][0]["hooks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"command","name":"keel-reminder","command":"rtk rewrite"}));
    settings["hooks"]["Stop"] = json!([{"command":"trellis legacy"},{"command":"keep"}]);
    let path = fixture.project.join(SETTINGS);
    put(&path, settings.to_string());
    let state = fixture.home.join("state");
    let state = state.to_str().unwrap();
    fixture.ok(&["migrate", "cleanup", "--state-dir", state]);
    assert_eq!(fs::read(&codex).unwrap(), codex_bytes);
    let cleaned = fixture.settings();
    assert_eq!(cleaned["hooks"]["Stop"], json!([{"command":"keep"}]));
    assert_eq!(
        cleaned["hooks"]["PreToolUse"],
        settings["hooks"]["PreToolUse"]
    );
    let original = format!("  {cleaned}\r\n");
    put(&path, &original);
    let report = fixture.ok(&["ablate", "--state-dir", state]);
    assert!(!codex.exists());
    let backup = Path::new(report["snapshotDir"].as_str().unwrap())
        .join("files")
        .join(SETTINGS);
    assert_eq!(fs::read(backup).unwrap(), original.as_bytes());
    let stripped = fs::read(&path).unwrap();
    assert_eq!(
        fixture.settings(),
        json!({"hooks":{
            "PreToolUse":[{"matcher":"^Bash$","hooks":[{"type":"command","name":"keel-reminder","command":"rtk rewrite"}]}],
            "Stop":[{"command":"keep"}]
        }})
    );
    put(&path, "{}");
    fixture.fail(&["restore", "--state-dir", state]);
    assert!(!fixture.project.join(".keel/config.yaml").exists());
    put(&path, stripped);
    fixture.ok(&["restore", "--state-dir", state]);
    assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
    assert_eq!(fs::read(&codex).unwrap(), codex_bytes);
}

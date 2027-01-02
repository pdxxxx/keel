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
const DESKTOP: &str = "claude-desktop-code";
const POWERSHELL: &[&str] = &[
    "hook",
    "install",
    "--host",
    DESKTOP,
    "--compact",
    "--powershell",
];
const CODEX: &str = ".codex/hooks.json";
const CODEX_INSTALL: &[&str] = &["hook", "install", "--host", "codex", "--compact"];
const CODEX_STATUS: &[&str] = &["hook", "status", "--host", "codex", "--compact"];
const CODEX_REMOVE: &[&str] = &["hook", "uninstall", "--host", "codex", "--compact"];
const AG_PROJECT: &str = ".agents/hooks.json";
const AG_GLOBAL: &str = ".gemini/config/hooks.json";
const AG_CONFIG: &str = ".gemini/config/config.json";
const AG_CLI: &str = ".gemini/antigravity-cli/settings.json";
const AG_INSTALL: &[&str] = &["hook", "install", "--host", "antigravity", "--compact"];
const AG_STATUS: &[&str] = &["hook", "status", "--host", "antigravity", "--compact"];
const AG_REMOVE: &[&str] = &["hook", "uninstall", "--host", "antigravity", "--compact"];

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

    fn ag_request(&self, command: &str) -> Value {
        json!({
            "hookEventName":"PreToolUse", "cwd":self.project, "workspacePaths":[self.project],
            "conversationId":"synthetic", "rootConversationId":"parent", "stepIdx":19,
            "transcriptPath":"not-read", "artifactDirectoryPath":"not-read",
            "modelName":"fixture", "lastUserInput":"not echoed",
            "toolCall":{"id":"call", "name":"run_command", "args":{
                "CommandLine":command, "Cwd":self.project, "WaitMsBeforeAsync":5000,
                "IsDaemon":false, "BypassSandbox":false, "NotificationTimeoutSeconds":30,
                "SafeToAutoRun":false, "toolSummary":"Check 文"
            }}
        })
    }

    fn antigravity(&self, request: Value) -> Value {
        wire(
            self.command(),
            "antigravity",
            request.to_string().as_bytes(),
        )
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

fn allowed(input: Value) -> Value {
    json!({"hookSpecificOutput":{
        "hookEventName":"PreToolUse",
        "permissionDecision":"allow",
        "permissionDecisionReason":"Keel compact auto-rewrite",
        "updatedInput":input
    }})
}

fn allowed_command(command: &str) -> Value {
    allowed(json!({"command":command}))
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
            allowed(expected)
        );
    }
    assert_eq!(before, fixture.snapshot());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

const CALCULATED: &str =
    "Get-ChildItem src | Select-Object Name,@{n='isRust';e={$_.Name -match 'rs$'}}";

fn powershell_payload(command: &str) -> Value {
    let mut request = payload(command);
    request["tool_name"] = json!("PowerShell");
    request
}

#[test]
fn display_pipeline_hooks_share_the_offline_proposal_and_never_execute_it() {
    let fixture = Fixture::marked();
    fixture.ok(INSTALL);
    fixture.ok(CODEX_INSTALL);
    let before = fixture.snapshot();
    for (original, format) in [
        (
            r#"rg -n -i -A37 'fn .*[(]|a\s*=' src src -g '!**/*.go' | Select-Object -First 12"#,
            "rg",
        ),
        (
            "git diff --unified=2 --no-ext-diff -- 'work tree' | Out-String",
            "git-diff",
        ),
        ("git diff --numstat -- backend | Out-String", "git-diff"),
        (
            "Get-Content src/main.rs | Where-Object { $_ -notmatch '警告|error' } | Out-String",
            "file-read",
        ),
        ("gc -Raw '文 path.rs' | Out-String", "file-read"),
        (
            "Get-Content -LiteralPath '文 path.txt' -Encoding UTF8 | Select-Object -Skip 10 -First 50",
            "file-read",
        ),
        (
            "Get-Process -Name go,compile,postgres -ErrorAction SilentlyContinue | Group-Object Name | Select-Object Name,Count",
            "ops-table",
        ),
    ] {
        let result = fixture.ok(&["rewrite", original]);
        assert_eq!(result["outcome"], "rewritten");
        let command = result["command"].as_str().unwrap();
        let tail = command.strip_prefix(original).unwrap();
        assert_eq!(
            tail.starts_with(" | Out-String -Stream"),
            format == "ops-table"
        );
        assert!(tail.contains(&format!("keel compact --format {format} ")));
        let mut request = powershell_payload(original);
        request["tool_input"]["description"] = json!("view");
        assert_eq!(
            fixture.dispatch(request),
            allowed(json!({"command":command,"description":"view"}))
        );
        let mut request = fixture.codex_request(original);
        request["tool_name"] = json!("exec_command");
        request["tool_input"] = json!({"cmd":original,"yield_time_ms":1000});
        assert_eq!(
            fixture.codex(request),
            allowed(json!({"cmd":command,"command":command,"yield_time_ms":1000}))
        );
        assert_eq!(fixture.dispatch(powershell_payload(command)), json!({}));
    }
    for command in [
        "rg --json hit | Select-Object -First 12",
        "rg -n hit | Select-Object -First 12 | Set-Content out",
        "rg -n hit | Select-Object -First 12 | unknown",
        "rg -n hit | Select-Object -First 12; git reset --hard",
        "git diff --numstat -z | Out-String",
        "Get-Content -LiteralPath data -Wait",
        "Get-Process | Select-Object @{n='x';e={$_.Name}}",
        "Get-Process | Format-Table > out",
    ] {
        assert_eq!(
            fixture.dispatch(powershell_payload(command)),
            json!({}),
            "{command}"
        );
    }
    assert_eq!(fixture.snapshot(), before);
}

#[cfg(windows)]
#[test]
fn powershell_preserves_utf8_and_the_native_exit_code_after_a_merge() {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    let fixture = Fixture::marked();
    let tools = fixture.temp.path().join("tools");
    let source = tools.join("synthetic.rs");
    put(
        &source,
        r#"
use std::{fs::OpenOptions, io::Write};
fn main() {
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), ["test"]);
    OpenOptions::new().append(true).create(true).open("calls").unwrap().write_all(b"x").unwrap();
    println!("synthetic 输出");
    eprintln!("error: fixture failed");
    std::process::exit(43);
}
"#,
    );
    let compiled = Command::new("rustc")
        .current_dir(&tools)
        .args(["--edition", "2024", "synthetic.rs", "-o", "cargo.exe"])
        .output()
        .unwrap();
    assert!(compiled.status.success(), "{compiled:?}");

    put(&fixture.project.join("文 件.rs"), "ignored\n中文 🦀\n");
    let filename = "synthetic localized sample 文.rs";
    put(
        &fixture.project.join(filename),
        "before\nneedle 中文\nafter\n".repeat(6),
    );
    let read = "gc -Encoding UTF8 -Last 1 '文 件.rs' | where { $_ -match '中文' }";
    let matches = format!(
        "sls -Path '{filename}' -Encoding UTF8 -Pattern 'needle' -SimpleMatch -Context 1,1"
    );
    let build = "cargo test 2>&1 | select -Last 8";
    let proposal = |input: &str| {
        let output = fixture.ok(&["rewrite", input]);
        let command = output["command"].as_str().unwrap();
        assert!(command.starts_with(input));
        command.to_owned()
    };
    let read = proposal(read);
    let matches = proposal(&matches);
    let build = proposal(build);
    let path = std::env::join_paths([
        tools.as_path(),
        Path::new(env!("CARGO_BIN_EXE_keel")).parent().unwrap(),
    ])
    .unwrap();
    for (index, shell) in ["powershell.exe", "pwsh.exe"].iter().enumerate() {
        let cli = fixture.command();
        let result = Command::new(shell)
            .creation_flags(CREATE_NO_WINDOW)
            .current_dir(&fixture.project)
            .env_clear()
            .envs(cli.get_envs().filter_map(|(key, value)| Some((key, value?))))
            .envs(["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"].into_iter()
                .filter_map(|key| Some((key, std::env::var_os(key)?))))
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("PATH", &path)
            .env("TEMP", fixture.temp.path())
            .env("TMP", fixture.temp.path())
            .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "[Console]::InputEncoding = [Text.UTF8Encoding]::new($true)\n\
                 [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)\n\
                 $old = $OutputEncoding\n\
                 $global:LASTEXITCODE = 17\n\
                 {read}\n\
                 if (!$? -or $LASTEXITCODE -ne 17) {{ exit 45 }}\n\
                 {matches}\n\
                 if (!$? -or $LASTEXITCODE -ne 17) {{ exit 47 }}\n\
                 {build}\n\
                 $success = $?\n\
                 if ([Console]::InputEncoding.GetPreamble().Length -ne 3 -or $old -ne $OutputEncoding) {{ exit 46 }}\n\
                 if ($success) {{ exit 0 }} else {{ exit $LASTEXITCODE }}"
            ))
            .stdin(Stdio::null())
            .output();
        if index == 1
            && result
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            eprintln!("pwsh.exe unavailable, checked Windows PowerShell only");
            continue;
        }
        let result = result.unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            result.status.code(),
            Some(43),
            "{shell}: {stdout}\n{stderr}"
        );
        assert_eq!(
            fs::read(fixture.project.join("calls")).unwrap(),
            vec![b'x'; index + 1]
        );
        for evidence in [
            "中文 🦀",
            "synthetic 输出",
            "fixture failed",
            "  1:before",
            "> 2:needle 中文",
            "  18:after",
        ] {
            assert!(stdout.contains(evidence), "{shell}: {stdout}\n{stderr}");
        }
        assert_eq!(stdout.matches(filename).count(), 1, "{shell}: {stdout}");
        assert_eq!(stdout.matches("needle 中文").count(), 6);
        assert!(!stdout.contains(['\u{feff}', '\u{fffd}']) && !stdout.contains("ignored"));
        println!("verified {shell}: UTF-8, one call, exit 43");
    }
}

#[test]
fn deny_rules_cover_the_original_stages_and_inserted_commands_in_every_scope() {
    let fixture = Fixture::marked();
    fixture.ok(INSTALL);
    fixture.ok(CODEX_INSTALL);
    let command = "Get-Process | Group-Object Name | Select-Object Name,Count";
    for (file, pattern) in [
        (fixture.home.join(SETTINGS), "PowerShell(Get-Process:*)"),
        (fixture.project.join(LOCAL), "PowerShell(Group-Object *)"),
        (fixture.project.join(LOCAL), "PowerShell(Select-Object *)"),
        (fixture.home.join(SETTINGS), "PowerShell(Out-String *)"),
        (
            fixture.project.join(LOCAL),
            "PowerShell(keel compact --format ops-table)",
        ),
        (fixture.home.join(SETTINGS), "keel compact *"),
    ] {
        put(&file, json!({"permissions":{"deny":[pattern]}}).to_string());
        assert_eq!(
            fixture.dispatch(powershell_payload(command)),
            json!({}),
            "{pattern}"
        );
        put(&file, "{}");
        assert_ne!(fixture.dispatch(powershell_payload(command)), json!({}));
    }
    let mut request = fixture.codex_request("git status | head -n 2");
    request["tool_name"] = json!("exec_command");
    put(
        &fixture.home.join(CODEX),
        json!({"permissions":{"deny":["exec_command(keel compact *)"]}}).to_string(),
    );
    assert_eq!(fixture.codex(request), json!({}));
}

#[test]
fn desktop_code_shares_claude_hooks_and_only_upgrades_the_owned_entry() {
    let fixture = Fixture::marked();
    let reminder = fixture.ok(&["hook", "install", "--host", DESKTOP]);
    assert_eq!(reminder["targets"][0]["host"], "claude");
    assert!(reminder["targets"][0].get("powershell").is_none());
    assert_eq!(fixture.ok(INSTALL)["targets"][0]["powershell"], true);
    let foreign = json!({"type":"command","command":"audit"});
    let mut settings = fixture.settings();
    // Simulate an existing 4.x Bash-only group shared with a user hook.
    settings["hooks"]["PreToolUse"][0]["matcher"] = json!("^Bash$");
    settings["hooks"]["PreToolUse"][0]["hooks"]
        .as_array_mut()
        .unwrap()
        .push(foreign.clone());
    put(&fixture.project.join(SETTINGS), settings.to_string());
    let mut request = powershell_payload("git status");
    request["tool_input"]["description"] = json!("status");
    request["tool_input"]["timeout"] = json!(5000);
    let expected = allowed(json!({
        "command":"keel run --compact -- git status","description":"status","timeout":5000
    }));
    assert_eq!(fixture.dispatch(request.clone()), expected);
    let before = fixture.snapshot();
    let preview = fixture.ok(&[POWERSHELL, &["--dry-run"]].concat());
    assert_eq!(preview["targets"][0]["powershell"], false);
    assert_eq!(fixture.snapshot(), before);
    let install = fixture.ok(POWERSHELL);
    assert_eq!(install["targets"][0]["powershell"], true);
    assert_eq!(fixture.ok(STATUS)["targets"], install["targets"]);
    assert_eq!(fixture.ok(INSTALL)["skipped"], json!([SETTINGS]));
    assert_eq!(fixture.ok(POWERSHELL)["skipped"], json!([SETTINGS]));
    assert_eq!(
        fixture.settings()["hooks"]["PreToolUse"],
        json!([
            {"matcher":"^Bash$","hooks":[foreign]},
            {"matcher":"^(Bash|PowerShell)$","hooks":[{"type":"command","command":COMPACT}]}
        ])
    );
    assert_eq!(fixture.dispatch(request.clone()), expected);
    assert_eq!(
        wire(fixture.command(), DESKTOP, request.to_string().as_bytes()),
        expected
    );
    assert_ne!(fixture.dispatch(payload("git status")), json!({}));
    fixture.ok(REMOVE);
    assert_eq!(fixture.ok(STATUS)["targets"][0]["installed"], false);
    fixture.ok(&["hook", "uninstall", "--host", DESKTOP]);
    assert_eq!(
        fixture.settings(),
        json!({"hooks":{"PreToolUse":[{"matcher":"^Bash$","hooks":[foreign]}]}})
    );
}

#[test]
fn powershell_requires_a_single_claude_compact_install_and_fails_open_on_uncertainty() {
    let fixture = Fixture::marked();
    let before = fixture.snapshot();
    fixture.fail(&["hook", "install", "--host", DESKTOP, "--powershell"]);
    fixture.fail(&[CODEX_INSTALL, &["--powershell"]].concat());
    fixture.fail(&[REMOVE, &["--powershell"]].concat());
    fixture.fail(&[
        "hook",
        "install",
        "--host",
        "claude,codex",
        "--compact",
        "--powershell",
    ]);
    assert_eq!(fixture.snapshot(), before);
    fixture.ok(&[POWERSHELL, &["--global"]].concat());
    let request = powershell_payload("cargo check");
    assert_ne!(fixture.dispatch(request.clone()), json!({}));
    assert_eq!(fixture.dispatch(powershell_payload(CALCULATED)), json!({}));
    for command in ["git status | Out-File log", "git $(pwd)", "git status `n"] {
        assert_eq!(fixture.dispatch(powershell_payload(command)), json!({}));
    }
    assert_eq!(
        fixture.dispatch(powershell_payload("git status; whoami")),
        allowed_command("keel run --compact -- git status; keel run --compact -- whoami")
    );
    for command in ["git --% status", "pwsh -c git status"] {
        assert_eq!(
            fixture.dispatch(powershell_payload(command)),
            allowed_command(&format!("keel run --compact -- {command}"))
        );
    }
    let mut extended = request.clone();
    extended["unknown"] = json!(false);
    extended["tool_input"]["unknown"] = json!(true);
    assert_eq!(
        fixture.dispatch(extended),
        allowed(json!({"command":"keel run --compact -- cargo check","unknown":true}))
    );
    for (field, value) in [
        ("permission_mode", json!("plan")),
        ("tool_name", json!("powershell")),
        ("hook_event_name", json!("PermissionRequest")),
    ] {
        let mut invalid = request.clone();
        invalid[field] = value;
        assert_eq!(fixture.dispatch(invalid), json!({}));
    }
    let local = fixture.project.join(LOCAL);
    for kind in ["allow", "ask", "deny"] {
        put(
            &local,
            json!({"permissions":{kind:["PowerShell(cargo *)"]}}).to_string(),
        );
        assert_eq!(
            fixture.dispatch(request.clone()) == json!({}),
            kind == "deny"
        );
    }
    let mut conflict = rtk("rtk rewrite");
    conflict["hooks"]["PreToolUse"][0]["matcher"] = json!("^PowerShell$");
    put(&local, conflict.to_string());
    assert_eq!(fixture.dispatch(request.clone()), json!({}));
    assert!(
        fixture
            .fail(&[POWERSHELL, &["--global"]].concat())
            .contains("RTK")
    );
    fixture.ok(&[
        "hook",
        "uninstall",
        "--host",
        DESKTOP,
        "--compact",
        "--global",
    ]);
    assert!(!fixture.home.join(SETTINGS).exists());
}

#[test]
fn claude_preserves_session_metadata_and_honors_explicit_denies() {
    let fixture = Fixture::marked();
    let settings = fixture.home.join(SETTINGS);
    let mut config = json!({"permissions":{
        "defaultMode":"bypassPermissions", "allow":[], "deny":[], "ask":[]
    }});
    put(&settings, config.to_string());
    fixture.ok(INSTALL);
    let mut request = payload("git diff --cached");
    request["permission_mode"] = json!("bypassPermissions");
    request["prompt_id"] = json!("prompt");
    request["scratchpad_dir"] = json!("not-read");
    request["agent_id"] = json!("agent");
    request["agent_type"] = json!("agent-type");
    request["model"] = json!("fixture");
    request["effort"] = json!({"level":"high"});
    request["context_window"] = json!({"context_window_size":200000});
    request["tool_input"]["description"] = json!("Check 文");
    let before = fixture.snapshot();
    let expected = allowed(
        json!({"command":"keel run --compact -- git diff --cached","description":"Check 文"}),
    );
    assert_eq!(fixture.dispatch(request.clone()), expected);
    assert_eq!(fixture.snapshot(), before);
    for kind in ["allow", "deny", "ask"] {
        config["permissions"][kind] = json!(["Bash(git *)"]);
        put(&settings, config.to_string());
        assert_eq!(
            fixture.dispatch(request.clone()),
            if kind == "deny" {
                json!({})
            } else {
                expected.clone()
            }
        );
        config["permissions"][kind] = json!([]);
    }
    for policy in [
        json!({"sandbox":{"enabled":true}}),
        json!({"disableAllHooks":true}),
        json!({"permissions":{"ask":["*"]}}),
    ] {
        put(&settings, policy.to_string());
        assert_eq!(
            fixture.dispatch(request.clone()),
            if policy["disableAllHooks"] == true {
                json!({})
            } else {
                expected.clone()
            }
        );
    }
    put(&settings, "{}");
    assert_eq!(fixture.dispatch(request), expected);
}

#[test]
fn shell_hooks_share_compound_rewrites_and_skip_unsafe_or_machine_input() {
    let fixture = Fixture::marked();
    fixture.ok(INSTALL);
    fixture.ok(CODEX_INSTALL);
    fixture.ok(AG_INSTALL);
    let check = |original: &str, rewritten: &str| {
        let expected = allowed_command(rewritten);
        assert_eq!(fixture.dispatch(payload(original)), expected, "{original}");
        assert_eq!(
            fixture.codex(fixture.codex_request(original)),
            expected,
            "{original}"
        );
        assert_eq!(
            fixture.antigravity(fixture.ag_request(original)),
            json!({"overwrite":{"CommandLine":rewritten}}),
            "{original}"
        );
    };
    for original in [
        "git",
        "git status ",
        "git  status",
        "git\tstatus",
        "git status 2>&1",
        "git status <x",
        "git status # comment",
        "git 'status'",
        "\"git\" status",
        "git sta\\tus",
        "git $what",
        "git\u{00a0}status",
        "git status *",
        "git commit",
        "git st",
        "cargo test --help",
        "cargo run",
        "cargo +nightly test",
        #[cfg(windows)]
        "npm test",
        #[cfg(not(windows))]
        "ls",
        "ls.exe",
        "rg -n --sort path assert_eq tests",
        "pwsh -c git status",
        "bash -c 'git status'",
        "./git status",
        "/bin/git status",
        "C:\\tools\\git.exe status",
        "git.exe status",
    ] {
        check(original, &format!("keel run --compact -- {original}"));
    }
    for (original, rewritten) in [
        #[cfg(not(windows))]
        (
            "git status | cat",
            "git status | cat | keel compact --format git-status",
        ),
        (
            "git status | cat.exe",
            "git status | cat.exe | keel compact --format git-status",
        ),
        (" git status", " keel run --compact -- git status"),
        (
            "git status && whoami",
            "keel run --compact -- git status && keel run --compact -- whoami",
        ),
        (
            "git status; whoami",
            "keel run --compact -- git status; keel run --compact -- whoami",
        ),
        (
            "git status || whoami",
            "keel run --compact -- git status || keel run --compact -- whoami",
        ),
        (
            "CI=true cargo test",
            "CI=true keel run --compact -- cargo test",
        ),
        (
            "cd web && npm test",
            "cd web && keel run --compact -- npm test",
        ),
    ] {
        check(original, rewritten);
    }
    for original in [
        "",
        "git status\n",
        "git status\r\nwhoami",
        "git status &",
        #[cfg(windows)]
        "git status | cat",
        "git status > x",
        "git $(echo status)",
        "git `echo status`",
        "git status\u{0000}",
        "git status --porcelain=v1",
        "git status -z",
        "git add -p",
        "cargo test --message-format=json",
        "cargo test -- --format json",
        "python",
        "rg --json pattern",
        "rg --json --sort path needle src",
        CALCULATED,
        #[cfg(windows)]
        "ls",
        #[cfg(windows)]
        "cat src/compact.rs",
        "cd",
        "Get-ChildItem Env:",
        "command git status",
        "env git status",
        "sudo git status",
        "doas git status",
        "rtk git status",
        "rtk bypass git status",
        "RTK.EXE git status",
        "keel hook emit",
        "keel run -- git status",
        "keel run --compact -- git status",
        "keel run --full -- git status",
        "git status && git reset --hard",
        "cd web && git push --force",
    ] {
        assert_eq!(
            fixture.dispatch(payload(original)),
            json!({}),
            "{original:?}"
        );
        assert_eq!(
            fixture.codex(fixture.codex_request(original)),
            json!({}),
            "{original:?}"
        );
        assert_eq!(
            fixture.antigravity(fixture.ag_request(original)),
            json!({}),
            "{original:?}"
        );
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
        ("hook_event_name", json!("PermissionRequest")),
        ("prompt_id", json!(3)),
        ("effort", json!("high")),
        ("context_window", json!({"context_window_size":"200000"})),
        ("permission_mode", json!("plan")),
        ("permission_mode", json!("acceptEdits")),
        ("permission_mode", Value::Null),
        ("permissionDecision", json!("allow")),
        ("tool_input", Value::Null),
        ("tool_input", json!(["git", "status"])),
    ] {
        let mut request = original.clone();
        request[field] = value.clone();
        let rejected = matches!(field, "hook_event_name" | "tool_input")
            || value == "Write"
            || value == "plan";
        assert_eq!(
            fixture.dispatch(request),
            if rejected {
                json!({})
            } else {
                allowed_command("keel run --compact -- git status")
            },
            "{field}"
        );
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
        if matches!(
            field,
            "command" | "dangerouslyDisableSandbox" | "run_in_background" | "sandbox_permissions"
        ) || request["tool_input"]["description"]
            .as_str()
            .is_some_and(|s| s.len() >= 16384)
        {
            assert_eq!(fixture.dispatch(request), json!({}), "{field}");
        } else {
            let mut expected = request["tool_input"].clone();
            expected["command"] = json!("keel run --compact -- git status");
            assert_eq!(fixture.dispatch(request), allowed(expected), "{field}");
        }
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
    let deadline = Instant::now() + Duration::from_secs(30);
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
fn compact_init_detects_home_hosts_and_honors_local_selection() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.home.join(".cursor")).unwrap();
    let before = fixture.snapshot();
    let preview = fixture.ok(&["compact", "init", "--global", "--dry-run"]);
    assert_eq!(preview["global"], true);
    assert_eq!(preview["created"], json!([".cursor/hooks.json"]));
    assert_eq!(fixture.snapshot(), before);
    let installed = fixture.ok(&["compact", "init"]);
    assert_eq!(installed["targets"].as_array().unwrap().len(), 1);
    assert_eq!(installed["targets"][0]["event"], "beforeShellExecution");
    assert!(fixture.home.join(".cursor/hooks.json").is_file());
    assert_eq!(
        fixture.ok(&["compact", "init", "--status"])["targets"],
        installed["targets"]
    );
    fixture.ok(&["compact", "init", "--uninstall"]);
    assert!(!fixture.home.join(".cursor/hooks.json").exists());
    fixture.fail(&["compact", "init", "--local", "--global"]);
    fixture.fail(&["compact", "init", "--host", "unknown"]);
    fixture.fail(&["compact", "init", "--local", "--host", "claude"]);
    fixture.fail(&["compact"]);
    fixture.fail(&["compact", "--format", "log", "init"]);

    let fixture = Fixture::marked();
    let local = &["compact", "init", "--local", "--host", "opencode,gemini"];
    let report = fixture.ok(local);
    assert_eq!(report["global"], false);
    assert_eq!(report["targets"].as_array().unwrap().len(), 2);
    let plugin = fixture.project.join(".opencode/plugins/keel-compact.ts");
    assert!(
        fs::read_to_string(&plugin)
            .unwrap()
            .contains("command.includes(")
    );
    assert!(fixture.project.join(".gemini/settings.json").is_file());
    let all = fixture.ok(&["compact", "init", "--local", "--host", "all", "--status"]);
    let targets = all["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 6);
    assert_eq!(targets.iter().filter(|t| t["installed"] == true).count(), 2);
    fixture.ok(&[local.as_slice(), &["--uninstall"]].concat());
    assert!(!plugin.exists());
    assert!(!fixture.project.join(".gemini/settings.json").exists());
}

#[test]
fn compact_init_only_replaces_rtk_explicitly_and_keeps_a_byte_exact_backup() {
    let fixture = Fixture::marked();
    let path = fixture.project.join(SETTINGS);
    let backup = fixture
        .project
        .join(".claude/settings.json.pre-keel-rtk.bak");
    let raw = format!("  {}\r\n", rtk("rtk rewrite"));
    put(&path, &raw);
    let before = fixture.snapshot();
    let local = &["compact", "init", "--local", "--host", "claude"];
    assert_eq!(fixture.ok(local)["skipped"], json!([SETTINGS]));
    let replace = [local.as_slice(), &["--replace-rtk"]].concat();
    let preview = fixture.ok(&[&replace[..], &["--dry-run"]].concat());
    assert_eq!(preview["backups"].as_array().unwrap().len(), 1);
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fixture.ok(&replace)["updated"], json!([SETTINGS]));
    assert_eq!(fs::read(backup).unwrap(), raw.as_bytes());
    assert_eq!(
        fixture.settings()["hooks"]["PreToolUse"][0]["matcher"],
        "^(Bash|PowerShell)$"
    );
    put(
        &fixture.project.join(".keel/compact.toml"),
        "passthrough_commands = ['cargo']",
    );
    assert_eq!(
        fixture.dispatch(payload("cargo test")),
        allowed_command("keel run --compact -- cargo test")
    );
    assert_eq!(
        fixture.dispatch(payload("cargo test && git status")),
        allowed_command("keel run --compact -- cargo test && keel run --compact -- git status")
    );
    for deny in ["Bash(git *)", "Bash(keel:*)"] {
        put(
            &fixture.project.join(LOCAL),
            json!({"permissions":{"deny":[deny]}}).to_string(),
        );
        assert_eq!(
            fixture.dispatch(payload("cd src && CI=1 git status && npm test")),
            json!({})
        );
    }
}

#[test]
fn compact_install_and_status_cover_all_six_hosts() {
    let fixture = Fixture::marked();
    let installed = fixture.ok(&["hook", "install", "--host", "all", "--compact"]);
    let targets = installed["targets"].as_array().unwrap();
    let names: Vec<_> = targets
        .iter()
        .map(|target| target["host"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "claude",
            "codex",
            "antigravity",
            "opencode",
            "cursor",
            "gemini"
        ]
    );
    assert!(targets.iter().all(|target| target["installed"] == true));
    assert_eq!(
        fixture.ok(&["hook", "status", "--compact"])["targets"],
        installed["targets"]
    );
    fixture.ok(&["hook", "uninstall", "--host", "all", "--compact"]);
    assert!(
        fixture.ok(&["hook", "status", "--compact"])["targets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|target| target["installed"] == false)
    );
    let before = fixture.snapshot();
    fixture.fail(&["hook", "install", "--host", "unknown", "--compact"]);
    assert_eq!(before, fixture.snapshot());
}

#[test]
fn antigravity_global_rewrites_only_command_line_and_preserves_orca_without_a_repo() {
    let fixture = Fixture::new();
    let path = fixture.home.join(AG_GLOBAL);
    let orca = json!({"orca-status":{
        "PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"orca status"}]}]
    }});
    put(&path, orca.to_string());
    put(
        &fixture.home.join(AG_CONFIG),
        json!({"userSettings":{
            "autoExecutionPolicy":"CASCADE_COMMANDS_AUTO_EXECUTION_EAGER",
            "enableTerminalSandbox":false, "permissionPreset":"AGENT_PERMISSION_PRESET_TURBO",
            "permissionGrantsV2Migrated":true
        }})
        .to_string(),
    );
    let status = [AG_STATUS, &["--global"]].concat();
    assert_eq!(fixture.ok(&status)["targets"][0]["installed"], false);
    let request = fixture.ag_request("git status");
    assert_eq!(fixture.antigravity(request.clone()), json!({}));
    fixture.ok(&["hook", "install", "--host", "agy", "--global", "--compact"]);
    assert_eq!(fixture.ok(&status)["targets"][0]["installed"], true);
    assert!(!fixture.project.join(AG_PROJECT).exists());
    let settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(settings["orca-status"], orca["orca-status"]);
    assert_eq!(
        settings["keel-compact"],
        json!({"PreToolUse":[{"matcher":"run_command","hooks":[{
            "type":"command","command":"keel hook emit --host antigravity --compact"
        }]}]})
    );
    let before = fixture.snapshot();
    for command in [
        "git status",
        "git diff --cached -- src/lib.rs",
        "rg -n 'read|write' -g '*.rs' src",
        "cargo check --workspace -j 2",
        "docker logs --tail 50 web",
        "kubectl get pods -A -o wide",
    ] {
        let mut input = fixture.ag_request(command);
        let expected =
            json!({"overwrite":{"CommandLine":format!("keel run --compact -- {command}")}});
        assert_eq!(fixture.antigravity(input.clone()), expected, "{command}");
        input["toolCall"]["args"]["SafeToAutoRun"] = json!(true);
        input["cwd"] = json!("");
        assert_eq!(fixture.antigravity(input), expected, "{command}");
    }
    assert_eq!(fixture.snapshot(), before);
    fixture.ok(&[AG_REMOVE, &["--global"]].concat());
    assert_eq!(fixture.antigravity(request.clone()), json!({}));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
        orca
    );
    put(&fixture.project.join(".keel/stray"), "not a marker");
    put(&fixture.project.join(AG_PROJECT), settings.to_string());
    assert_eq!(fixture.antigravity(request), json!({}));
}

#[test]
fn antigravity_requires_one_enabled_native_registration_and_unambiguous_workspace() {
    let fixture = Fixture::marked();
    let path = fixture.project.join(AG_PROJECT);
    let global = [AG_INSTALL, &["--global"]].concat();
    let request = json!({
        "hookEventName":"PreToolUse", "workspacePaths":[fixture.project],
        "toolCall":{"name":"run_command","args":{"CommandLine":"git log -n 12"}}
    });
    fixture.ok(AG_INSTALL);
    let mut command = fixture.command();
    command.current_dir(&fixture.home);
    assert_eq!(
        wire(command, "agy", request.to_string().as_bytes()),
        json!({"overwrite":{"CommandLine":"keel run --compact -- git log -n 12"}})
    );
    assert!(fixture.fail(&global).contains("already installed"));
    let original = fs::read(&path).unwrap();
    put(&fixture.home.join(AG_GLOBAL), &original);
    assert_eq!(fixture.antigravity(request.clone()), json!({}));
    put(&fixture.home.join(AG_GLOBAL), "{}");
    let mut settings: Value = serde_json::from_slice(&original).unwrap();
    settings["keel-compact"]["enabled"] = json!(false);
    put(&path, settings.to_string());
    assert_eq!(fixture.ok(AG_STATUS)["targets"][0]["installed"], false);
    assert_eq!(fixture.antigravity(request.clone()), json!({}));
    settings["keel-compact"]["enabled"] = json!(true);
    settings["duplicate"] = settings["keel-compact"].clone();
    put(&path, settings.to_string());
    assert_eq!(fixture.antigravity(request), json!({}));
}

#[test]
fn antigravity_rejects_permission_requests_ambiguous_arguments_and_unsafe_commands() {
    let fixture = Fixture::marked();
    fixture.ok(AG_INSTALL);
    let original = fixture.ag_request("git status");
    let before = fixture.snapshot();
    assert_ne!(fixture.antigravity(original.clone()), json!({}));
    for (field, value) in [
        ("hookEventName", json!("PermissionRequest")),
        ("hookEventName", json!("PostToolUse")),
        (
            "toolCall",
            json!({"name":"Bash","args":{"CommandLine":"git status"}}),
        ),
        ("workspacePaths", json!([fixture.home, fixture.project])),
        ("cwd", json!(fixture.home)),
        ("permissionOverrides", json!(["command(*)"])),
        ("decision", json!("auto_approve")),
    ] {
        let mut request = original.clone();
        request[field] = value;
        let compatible = matches!(field, "workspacePaths" | "permissionOverrides" | "decision");
        assert_eq!(
            fixture.antigravity(request),
            if compatible {
                json!({"overwrite":{"CommandLine":"keel run --compact -- git status"}})
            } else {
                json!({})
            },
            "{field}"
        );
    }
    for (field, value) in [
        ("CommandLine", json!(["git", "status"])),
        ("IsDaemon", json!(true)),
        ("BypassSandbox", json!(true)),
        ("SafeToAutoRun", json!("true")),
        ("WaitMsBeforeAsync", json!(-1)),
        ("NotificationTimeoutSeconds", json!("30")),
        ("Cwd", json!(fixture.home)),
        ("env", json!({})),
        ("permissionOverrides", json!([])),
    ] {
        let mut request = original.clone();
        request["toolCall"]["args"][field] = value;
        let rejected = matches!(field, "CommandLine" | "IsDaemon" | "BypassSandbox");
        assert_eq!(
            fixture.antigravity(request),
            if rejected {
                json!({})
            } else {
                json!({"overwrite":{"CommandLine":"keel run --compact -- git status"}})
            },
            "{field}"
        );
    }
    let duplicate = original.to_string().replace(
        "\"CommandLine\":",
        "\"CommandLine\":\"other\",\"CommandLine\":",
    );
    assert_eq!(
        wire(fixture.command(), "agy", duplicate.as_bytes()),
        json!({})
    );
    for command in [
        "rg --json needle",
        "docker logs -f web",
        "kubectl delete pod web",
    ] {
        assert_eq!(fixture.antigravity(fixture.ag_request(command)), json!({}));
        assert_eq!(fixture.dispatch(payload(command)), json!({}));
    }
    assert_eq!(fixture.snapshot(), before);
}

#[test]
fn antigravity_checks_rtk_and_command_policy_without_changing_settings_or_blocking_removal() {
    let fixture = Fixture::marked();
    let config = fixture.home.join(AG_CONFIG);
    let cli = fixture.home.join(AG_CLI);
    let global = fixture.home.join(AG_GLOBAL);
    let rtk = json!({"rtk-rewrite":{"PreToolUse":[
        {"matcher":"run_command","hooks":[{"type":"command","command":"rtk rewrite"}]}
    ]}});
    put(&config, json!({"plugins":{"rtk":false}}).to_string());
    let mut disabled = rtk.clone();
    disabled["rtk-rewrite"]["enabled"] = json!(false);
    put(&global, disabled.to_string());
    fixture.ok(AG_INSTALL);
    let request = fixture.ag_request("docker ps");
    assert_ne!(fixture.antigravity(request.clone()), json!({}));
    for (file, settings) in [
        (&config, json!({"plugins":{"rtk":true}})),
        (&config, json!({"plugins":{"rtk":{"enabled":true}}})),
        (&global, rtk),
    ] {
        put(file, settings.to_string());
        let before = fixture.snapshot();
        assert!(fixture.fail(AG_INSTALL).contains("RTK"));
        assert!(fixture.ok(AG_STATUS)["notes"].to_string().contains("RTK"));
        assert_eq!(fixture.antigravity(request.clone()), json!({}));
        assert_eq!(fixture.snapshot(), before);
        put(file, "{}");
    }
    for (file, settings) in [
        (
            &config,
            json!({"userSettings":{"enableTerminalSandbox":true}}),
        ),
        (
            &config,
            json!({"userSettings":{"permissionGrantsV2":{"deny":["command(git)"]}}}),
        ),
        (&config, json!({"permissions":{"ask":["command(*)"]}})),
        (&cli, json!({"permissions":{"allow":["command(keel)"]}})),
        (&cli, json!({"permissions":{"deny":["unsandboxed(git)"]}})),
    ] {
        put(file, settings.to_string());
        assert_eq!(
            fixture.antigravity(request.clone()),
            json!({"overwrite":{"CommandLine":"keel run --compact -- docker ps"}})
        );
        put(file, "{}");
    }
    put(
        &config,
        json!({"permissions":{"deny":["command(docker)"]}}).to_string(),
    );
    assert_eq!(fixture.antigravity(request.clone()), json!({}));
    put(&config, "{}");
    assert_ne!(fixture.antigravity(request.clone()), json!({}));
    put(&config, r#"{"plugins":{"rtk":true},"plugins":{}}"#);
    assert_eq!(fixture.antigravity(request), json!({}));
    fixture.ok(AG_REMOVE);
    assert!(!fixture.project.join(AG_PROJECT).exists());
    put(&config, "{}");
    let install = [AG_INSTALL, &["--global"]].concat();
    fixture.ok(&install);
    put(
        &fixture.project.join(AG_PROJECT),
        json!({"other":{"PreToolUse":[{"matcher":"*","hooks":[{"command":"rtk rewrite"}]}]}})
            .to_string(),
    );
    let before = fixture.snapshot();
    assert!(fixture.fail(&install).contains("RTK"));
    assert_eq!(
        fixture.antigravity(fixture.ag_request("git status")),
        json!({})
    );
    assert_eq!(fixture.snapshot(), before);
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
        6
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
        let expected = allowed_command(&format!("keel run --compact -- {original}"));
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
fn developer_commands_are_parsed_not_prefix_matched() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    fixture.ok(INSTALL);
    for command in [
        "git diff",
        "git log",
        "git --no-pager diff --cached -- src/lib.rs",
        "git log -n 12",
        "git show HEAD",
        "git grep -n needle src",
        "git -C crates/api status -sb --untracked-files=no",
        "git -C 'test project' --no-pager log --graph --decorate --oneline -15",
        "git --no-pager diff --check --staged",
        "git diff -U0 HEAD~1 -- \"src/file name.rs\"",
        "git log --first-parent --max-count=12",
        "git grep -n -E -e 'fn (read|write)' -- src",
        "cargo test --locked -p crate_name --test api -- --test-threads=1",
        "cargo clippy --all-targets --all-features -- -D warnings",
        "cargo check --workspace -j 2",
        "cargo fmt --all --check",
        "cargo fmt --all -- --check",
        "cargo build --target x86_64-pc-windows-msvc --features ui,cli -j4",
        "cargo test --package=core --lib -- --skip slow --test-threads 2",
        "cargo test --color never -- --format pretty",
        "cargo check --workspace --exclude demo --profile dev",
        "pytest -q tests/test_api.py::test_ok",
        "pytest --tb short --color no --verbose --durations=0",
        "python3 -m pytest -vv -k token",
        "python -m unittest discover -v",
        "py -m pytest --tb=short --maxfail=2 -k 'parser and not slow'",
        "python -m unittest discover -s tests -p 'test_*.py'",
        "python3 -m ruff check --no-cache src",
        "uv run --no-sync pytest -ra tests",
        "uv run --no-sync python -m mypy --strict src",
        "node --test npm/test.mjs",
        "node --test --test-reporter tap",
        "node --test-reporter=spec --test --test-timeout 5000 --test-shard=1/2",
        "node --test --test-concurrency=2 --test-name-pattern 'read file' tests/api.test.js",
        "node node_modules/typescript/bin/tsc --noEmit -p tsconfig.json",
        #[cfg(windows)]
        r"node .\node_modules\typescript\bin\tsc --noEmit --pretty false",
        "node node_modules/eslint/bin/eslint.js src",
        "node node_modules/vitest/vitest.mjs run -t 'parse header'",
        "bun run typecheck",
        "bun test --timeout=1000 -t 'parse request'",
        "deno fmt --check src",
        "deno lint src",
        "rg -n \"needle\" src",
        "rg -n 'read|write' -g '*.rs' src",
        "rg -F -n 搜索 src",
        "rg -n --context 2 --type rust 'pub fn search' src",
        "rg -n -C3 --glob 'src/**/*.rs' -e 'foo|bar' -e '中文 搜索'",
        r#"rg -ni -m 5 --no-heading "^\\s*fn (read|write)" "src dir""#,
        #[cfg(windows)]
        r#"rg -n -A2 "pub fn" .\src\compact"#,
        "go test -v ./...",
        "go build ./...",
        "bun test",
        "deno test",
        "go vet ./...",
        "go test ./... -run '^Test(Read|Write)' -count=2 -timeout=30s",
        "dotnet test App.sln --framework net8.0 --verbosity minimal",
        "cmake --build build --config Release --parallel 4",
        "ctest --test-dir build --output-on-failure -R 'Parser|Lexer' -j2",
        "ninja -C build -j 4",
        "make -j8 test",
        "swift test --filter ParserTests",
        "dotnet build App.sln --no-restore",
        "dotnet test -c Release --no-build",
        "ruff check src",
        "mypy src",
        #[cfg(not(windows))]
        "npm test",
        #[cfg(not(windows))]
        "npm run build",
        #[cfg(not(windows))]
        "pnpm typecheck",
        #[cfg(not(windows))]
        "yarn run test:unit",
        #[cfg(not(windows))]
        "mvn -B verify",
        #[cfg(not(windows))]
        "gradle test --offline",
    ] {
        let reply = fixture.codex(fixture.codex_request(command));
        assert_eq!(
            reply["hookSpecificOutput"]["updatedInput"]["command"],
            format!("keel run --compact -- {command}")
        );
        assert_eq!(
            fixture.dispatch(payload(command)),
            allowed_command(&format!("keel run --compact -- {command}")),
            "{command}"
        );
    }
    for command in [
        "git diff --output=bad",
        "git log --exec=x",
        "git grep -n --open-files-in-pager needle",
        "git -C .. status",
        "git -C . -c core.pager=more log",
        "git -C src push origin main",
        "git log --format=%H",
        "git diff --no-index a b",
        "git diff --cached --output out",
        "cargo test --config other.toml",
        "cargo check -p ../other",
        "cargo fmt --all",
        "cargo build --target-dir /tmp",
        "pytest -p plugin",
        "pytest --junitxml=out.xml",
        "pytest -k 'one or two' && echo done",
        "uv run python -m pytest",
        "uv run --no-sync python -c print",
        "uv run --no-sync ruff check --fix",
        "python -m pip install demo",
        "node node_modules/typescript/bin/tsc --outDir dist",
        "node other/node_modules/typescript/bin/tsc --noEmit",
        "node node_modules/eslint/bin/eslint.js --fix src",
        "node other.js",
        "bun run publish",
        "deno fmt src",
        "rg --pre other needle",
        "rg -n -e 'read file' --pre tool src",
        "rg -n 'a; b' src",
        "rg -n \"bad $env:TEMP\" src",
        "rg -n 'one'\"two\"",
        "rg -n -C bad needle src",
        "rg -n -e",
        "rg --files",
        r"rg -n needle ..\src",
        r"rg -n needle C:\private",
        "git diff -- '../other file.rs'",
        "git log -n --all",
        "go test -exec other",
        "go test -run Test -json",
        "go test -timeout=0 ./...",
        "dotnet test --logger trx",
        "cmake --build build --target install",
        "cmake --build build -- -t clean",
        "ctest --output-junit report.xml",
        "ninja -t clean",
        "make clean",
        "make -f Makefile.local",
        "gradle publish",
        "mvn deploy",
        "swift test --enable-code-coverage",
        "pnpm dlx arbitrary",
        "yarn add package",
        #[cfg(windows)]
        "pnpm run build",
        #[cfg(windows)]
        "npm run test:unit",
        #[cfg(windows)]
        "mvn test",
        "dotnet build @args",
        "ruff check --fix src",
        "npm run deploy",
    ] {
        assert_eq!(
            fixture.codex(fixture.codex_request(command)),
            allowed_command(&format!("keel run --compact -- {command}")),
            "{command}"
        );
    }
    assert_eq!(
        fixture.codex(fixture.codex_request("go test ./...;whoami")),
        allowed_command("keel run --compact -- go test ./...;keel run --compact -- whoami")
    );
    for command in [
        "git status --porcelain",
        "cargo test -- --json",
        "cargo test --features --message-format=json",
        "cargo test -- --skip --format=json",
        "node --test --watch",
        "node node_modules/vitest/vitest.mjs run --watch",
        "rg -n \"$(whoami)\" src",
        "rg -n -e --json needle",
        "rg -n 'one'|more",
        "rg -n 'one' 'two' > file",
        "rg -n \"unclosed src",
        "rg -n 'foo\nbar' src",
        "rg -n --glob '*.rs' --json needle src",
    ] {
        assert_eq!(
            fixture.codex(fixture.codex_request(command)),
            json!({}),
            "{command}"
        );
    }
}

#[test]
fn test_options_preserve_host_pipelines_and_bypass_custom_reporters() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    fixture.ok(INSTALL);
    for (source, format) in [
        (
            "node --test --test-reporter=tap --test-timeout 0",
            "node-test",
        ),
        (
            "node --test-reporter spec --test --test-shard 1/2",
            "node-test",
        ),
        (
            "python -m pytest --tb short --color no --verbose --durations=0",
            "pytest",
        ),
        ("cargo test --color never -- --format pretty", "cargo-test"),
    ] {
        let command = format!("{source} | tail -n 20");
        let expected = allowed_command(&format!("{command} | keel compact --format {format}"));
        assert_eq!(fixture.codex(fixture.codex_request(&command)), expected);
        assert_eq!(fixture.dispatch(payload(&command)), expected);
    }
    for source in [
        "node --test --test-reporter=./custom.mjs",
        "node --test-reporter ./custom.mjs --test",
        "node --test-reporter ./custom.mjs script.mjs",
        "node script.mjs --test-reporter=./custom.mjs",
        "node script.mjs 'x --test hello'",
        "node --test-reporter=junit --test",
        "node --test --test-reporter spec --test-reporter-destination stdout",
        "node --test-reporter spec --test --test-reporter=tap",
        "node script.js --test --test-reporter spec",
        "node --test --test-shard 0/1",
        "node --test-timeout 2147483648 --test",
    ] {
        for command in [source.to_owned(), format!("{source} | tail -n 20")] {
            assert_eq!(
                fixture.codex(fixture.codex_request(&command)),
                json!({}),
                "{command}"
            );
            assert_eq!(fixture.dispatch(payload(&command)), json!({}), "{command}");
        }
    }
}

#[test]
fn bash_hooks_accept_explicit_operations_without_executing_them() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    fixture.ok(INSTALL);
    let before = fixture.snapshot();
    for command in [
        "docker ps -a --filter status=running",
        "docker container ls --last 8",
        "docker image ls --digests",
        "docker stats --no-stream web",
        "docker logs --since 10m --tail=200 api",
        "docker logs -n100 api",
        "docker compose --profile local stats --no-stream",
        "docker compose -f docker-compose.yml -p demo ps -a",
        "docker compose logs --no-color --tail 80 web api",
        "docker-compose ps",
        "podman logs --tail 50 web",
        "podman system df",
        "kubectl get pods -A -o wide",
        "kubectl -n tools get deploy,svc",
        "kubectl get pods -l 'app=worker,env=dev'",
        "kubectl get events --sort-by=.lastTimestamp",
        "kubectl events --for pod/worker --types Warning",
        "kubectl describe service/api -n tools",
        "kubectl top nodes --sort-by cpu",
        "kubectl logs deployment/api -c app --tail=100 --previous",
        "kubectl --namespace=ops logs -l app=worker --tail 10",
        "kubectl rollout status deployment/api --watch=false",
        "helm list -A",
        "helm history api -n demo --max 5",
        "helm lint charts/app --strict",
        "systemctl --no-pager status api.service",
        "systemctl list-units --type=service --state=failed --no-pager",
        "journalctl -u nginx.service -n 100 --no-pager",
        "journalctl --boot --lines=75 -p warning",
        "journalctl -n50 --unit api.service",
        "tail -n 200 /var/log/nginx/error.log",
        "head -n 40 'service logs/worker.log'",
        "df -hT /",
        "du -sh build",
        "free -h",
        "lsblk -f",
        "tasklist /svc",
        "gh run list -R example/api --branch main --limit 10",
        "gh run view 12345678 --exit-status",
        "gh pr checks 123 --required",
        "gh pr status",
        "gh issue list --state open",
        "glab ci list --per-page 20",
        "aws codebuild list-builds --max-items 10 --no-cli-pager --output table",
        "terraform validate -no-color",
        "terraform -chdir=infra fmt -check",
        "tofu fmt -check -recursive infra",
        "ansible-playbook --syntax-check site.yml",
        "ansible-lint --offline roles",
        "shellcheck scripts/build.sh",
        "yamllint .",
        "hadolint Dockerfile",
        "actionlint .github/workflows/ci.yml",
        "git branch -vv",
        "git worktree list --verbose",
        "git stash list",
        "cargo tree --locked --depth 2",
        "cargo nextest run --workspace",
        "rustfmt --check src/lib.rs",
        "uv pip list",
        "go list -m all",
        "dotnet list package --include-transitive",
        "python -m pip check",
        "python -m black --check src",
        "poetry check --lock",
        "node node_modules/jest/bin/jest.js --ci --runInBand",
        "node node_modules/prettier/bin/prettier.cjs --check src",
        "meson test -C build --print-errorlogs",
        "bazel test //app:unit",
        "zig build test",
        "php -l src/app.php",
        "ruby -c app.rb",
        #[cfg(not(windows))]
        "bundle exec rspec spec",
        #[cfg(not(windows))]
        "flutter analyze lib",
        #[cfg(not(windows))]
        "tsc --noEmit --pretty false",
        #[cfg(not(windows))]
        "vitest run",
        #[cfg(not(windows))]
        "npm ls --depth=0",
        #[cfg(not(windows))]
        "pnpm why typescript",
        #[cfg(not(windows))]
        "grep -rn 'fn run' src",
        #[cfg(not(windows))]
        "ps -e",
        #[cfg(not(windows))]
        "vmstat -s",
        #[cfg(not(windows))]
        "gcloud builds list --limit 10",
        #[cfg(not(windows))]
        "az pipelines runs list --top 10 -o table",
    ] {
        let actual = fixture.codex(fixture.codex_request(command));
        assert_eq!(
            actual,
            allowed_command(&format!("keel run --compact -- {command}")),
            "{command}"
        );
    }
    for command in ["docker ps", "kubectl get pods"] {
        assert_eq!(
            fixture.dispatch(payload(command)),
            allowed_command(&format!("keel run --compact -- {command}"))
        );
    }
    assert_eq!(fixture.snapshot(), before);
}

#[test]
fn codex_rewrites_general_operations_and_skips_streams_wrappers_and_denials() {
    let fixture = Fixture::marked();
    fixture.ok(CODEX_INSTALL);
    for command in [
        "docker exec api env",
        "docker inspect api",
        "docker compose config",
        "docker compose down",
        "docker compose -f compose.yml up -d",
        "docker logs api",
        "docker logs --tail all api",
        "docker logs --tail -1 api",
        "docker logs --tail=10001 app",
        "docker logs -n10 --tail 50 app",
        "docker logs --since --tail 100 10m app",
        "docker stats",
        "docker stats --no-stream=false",
        "docker ps -q",
        "docker --host tcp://remote ps",
        "kubectl get secrets -A",
        "kubectl get pods,secrets",
        "kubectl get secret/db",
        "kubectl get pod/app secret/db",
        "kubectl get configmap",
        "kubectl describe secret/x",
        "kubectl describe pod/api",
        "kubectl describe service/api --kubeconfig foo",
        "kubectl get pods --token fake",
        "kubectl get --kubeconfig file pods",
        "kubectl get pods --sort-by=.data.token",
        "kubectl top pods --as root",
        "kubectl apply -f web.yaml",
        "kubectl logs web --tail=-1",
        "kubectl logs web --tail=5 --tail=10",
        "kubectl logs app",
        "kubectl rollout status deployment/api",
        "kubectl rollout restart deployment/api",
        "helm get values api",
        "helm upgrade api charts/api",
        "systemctl restart nginx",
        "systemctl status --host remote api",
        "systemctl show api",
        "journalctl -u -n100 api",
        "journalctl --vacuum-time=1d",
        "tail -n 10 /var/log/../../private.log",
        "head -n 10 .env",
        "df --output=source",
        "du -sh ../other",
        "free -s 1",
        "ps aux",
        "vmstat 2",
        "grep -n pattern",
        "grep -n -f patterns.txt src",
        "tasklist /fo csv",
        "gh run rerun 100",
        "gh run view 100 --log",
        "gh auth token",
        "gh pr merge 42",
        "glab ci run",
        "aws configure list",
        "aws codepipeline list-pipelines",
        "terraform plan",
        "terraform show",
        "terraform validate -json",
        "terraform fmt -check=false",
        "terraform fmt file.tf -check",
        "tofu fmt -recursive",
        "ansible-playbook site.yml",
        "ansible-playbook --syntax-check play.yml --extra-vars user=abc",
        "git branch next",
        "git tag release",
        "git worktree remove tmp",
        "git stash pop",
        "uv pip install foo",
        "black src",
        "poetry publish",
        "node node_modules/prettier/bin/prettier.cjs --write src",
        "bazel run //app:deploy",
        "zig build install",
        "php -r run",
        "ruby -e run",
    ] {
        assert_eq!(
            fixture.codex(fixture.codex_request(command)),
            allowed_command(&format!("keel run --compact -- {command}")),
            "{command}"
        );
    }
    assert_eq!(
        fixture.codex(fixture.codex_request("docker ps && whoami")),
        allowed_command("keel run --compact -- docker ps && keel run --compact -- whoami")
    );
    for command in [
        "docker compose logs -f --tail 50",
        "docker logs --tail=1 --follow api",
        "docker ps --format json",
        "kubectl config view --raw",
        "kubectl get pods -o json",
        "kubectl -n prod get nodes --output=yaml",
        "kubectl get pods --raw /api",
        "kubectl get pods --watch",
        "kubectl delete pod demo",
        "podman system prune",
        "oc delete pod demo",
        "kubectl events --watch",
        "kubectl logs web -f --tail=20",
        "helm list --output json",
        "journalctl -n 10 -f",
        "journalctl -n 20 --output=json",
        "tail -f app.log",
        "npm ls --json",
        "gh run list --json name",
        "aws codebuild list-builds --output json --no-cli-pager",
        "terraform apply",
        "python -m pip list --format json",
        "node node_modules/jest/bin/jest.js --ci --watch",
        "kubectl get pods | more",
        "sudo systemctl status api",
        "keel run --compact -- docker ps",
        "rtk docker ps",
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
        if matches!(field, "permissionDecision" | "cwd" | "turn_id") {
            assert_eq!(
                fixture.codex(request),
                allowed_command("keel run --compact -- git status")
            );
        } else if request["tool_input"]["timeout"] == 100 {
            assert_eq!(
                fixture.codex(request),
                allowed(json!({"command":"keel run --compact -- git status","timeout":100}))
            );
        } else {
            assert_eq!(fixture.codex(request), json!({}), "{field}");
        }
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
    assert_eq!(all["targets"][2]["host"], "antigravity");
    assert_eq!(all["targets"][2]["installed"], false);
    assert_eq!(fixture.ok(INSTALL)["skipped"], json!([SETTINGS]));
    assert_eq!(
        fixture.ok(&["doctor"])["hooks"].as_array().unwrap().len(),
        6
    );
    assert_eq!(
        fixture.settings()["hooks"]["PreToolUse"][1],
        json!({"matcher":"^(Bash|PowerShell)$","hooks":[{"type":"command","command":COMPACT}]})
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
fn later_rtk_disable_or_deny_suppresses_rewrite_but_does_not_prevent_rollback() {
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
        assert_eq!(
            fixture.dispatch(payload("git status")) == json!({}),
            kind == "deny"
        );
    }
    for policy in [
        json!({"sandbox":{"enabled":true}}),
        json!({"permissions":{"defaultMode":"acceptEdits"}}),
        json!({"disableAllHooks":true}),
    ] {
        put(&fixture.project.join(LOCAL), policy.to_string());
        assert_eq!(
            fixture.dispatch(payload("git status")) == json!({}),
            policy["disableAllHooks"] == true
        );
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
            {"matcher":"^(Bash|PowerShell)$","hooks":[entry]}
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
            "PreToolUse":[{"matcher":"^(Bash|PowerShell)$","hooks":[{"type":"command","name":"keel-reminder","command":"rtk rewrite"}]}],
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

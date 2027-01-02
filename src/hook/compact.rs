mod antigravity;
pub(super) mod cursor_gemini;
pub(crate) mod init;
pub(super) mod opencode;

use super::{Host, Mode, Registration, Target, strict};
use crate::{compact::RewriteOutcome, paths};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

pub(super) const EVENT: &str = "PreToolUse";
pub(crate) const HOSTS: [Host; 6] = [
    Host::Claude,
    Host::Codex,
    Host::Antigravity,
    Host::Opencode,
    Host::Cursor,
    Host::Gemini,
];
const INPUT_LIMIT: u64 = 64 * 1024;
const OUTPUT_LIMIT: usize = 16 * 1024;
const SETTINGS_LIMIT: u64 = 512 * 1024;

pub(crate) fn validate_target(target: Target, _mode: Mode) -> Result<()> {
    ensure!(
        target.0.is_none_or(|host| HOSTS.contains(&host)),
        "Unsupported compact hook target"
    );
    Ok(())
}

fn rtk_name(text: &str) -> bool {
    text.split(|character: char| !character.is_ascii_alphanumeric())
        .any(|word| word.eq_ignore_ascii_case("rtk"))
}

pub(super) fn mentions_rtk(value: &Value) -> bool {
    match value {
        Value::String(text) => rtk_name(text),
        Value::Array(items) => items.iter().any(mentions_rtk),
        Value::Object(object) => object.values().any(mentions_rtk),
        _ => false,
    }
}

fn shell_matcher(matcher: Option<&Value>, tool: &str) -> bool {
    let Some(pattern) = matcher.and_then(Value::as_str) else {
        return true;
    };
    pattern.is_empty()
        || pattern == "*"
        || regex::RegexBuilder::new(pattern)
            .size_limit(64 * 1024)
            .build()
            .map_or(true, |pattern| pattern.is_match(tool))
}

#[derive(Default)]
struct Conflicts {
    rtk: bool,
    disabled: bool,
    compact_scope: Option<&'static str>,
    deny: Vec<String>,
}

pub(super) fn user_file(host: Host, home: &Path) -> Result<(PathBuf, &'static str)> {
    let redirect = match host {
        Host::Claude => env::var_os("CLAUDE_CONFIG_DIR").map(|path| (path, "settings.json")),
        Host::Codex => env::var_os("CODEX_HOME").map(|path| (path, "hooks.json")),
        _ => None,
    };
    if let Some((directory, filename)) = redirect {
        let directory = PathBuf::from(directory);
        local_root(&directory)?;
        ensure!(
            directory.parent().is_some()
                && !directory
                    .components()
                    .any(|part| part == std::path::Component::ParentDir),
            "Invalid settings directory"
        );
        paths::check_write(directory.ancestors().last().unwrap(), &directory)?;
        if !super::same_settings_path(&directory.join(filename), &home.join(host.global_file())) {
            return Ok((directory, filename));
        }
    }
    Ok((home.to_owned(), host.global_file()))
}

fn local_root(root: &Path) -> Result<()> {
    ensure!(root.is_absolute(), "Expected an absolute settings root");
    #[cfg(windows)]
    ensure!(
        matches!(root.components().next(), Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_))),
        "Unsupported settings root"
    );
    Ok(())
}

impl Conflicts {
    fn read(root: &Path, file: &str, scope: &str) -> Result<Option<Vec<u8>>> {
        local_root(root)?;
        let path = root.join(file);
        if root.try_exists()? {
            ensure!(
                !paths::linked_entry(&root.symlink_metadata()?),
                "Refusing a linked {scope} settings root"
            );
        }
        paths::check_write(root, &path)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(path.is_file(), "Expected a file at {file}");
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(SETTINGS_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= SETTINGS_LIMIT,
            "Oversized {scope} settings"
        );
        Ok(Some(bytes))
    }

    fn settings(root: &Path, file: &str, scope: &str) -> Result<Option<Value>> {
        let Some(bytes) = Self::read(root, file, scope)? else {
            return Ok(None);
        };
        let settings = strict::decode(&bytes).with_context(|| format!("Invalid JSON in {file}"))?;
        ensure!(settings.is_object(), "Expected a JSON object in {file}");
        Ok(Some(settings))
    }

    fn inspect(
        &mut self,
        root: &Path,
        file: &str,
        scope: &'static str,
        host: Host,
        preview: Option<&Value>,
    ) -> Result<()> {
        if host == Host::Codex {
            let config = if file == "hooks.json" {
                "config.toml"
            } else {
                ".codex/config.toml"
            };
            if let Some(bytes) = Self::read(root, config, scope)? {
                let text = std::str::from_utf8(&bytes)?;
                self.rtk |= text.contains(EVENT) && rtk_name(text);
            }
        }
        let disk;
        let settings = if let Some(settings) = preview {
            settings
        } else {
            disk = Self::settings(root, file, scope)?;
            let Some(settings) = &disk else { return Ok(()) };
            settings
        };
        ensure!(settings.is_object(), "Expected a JSON object in {file}");
        let registration = Registration::Compact(host);
        if matches!(host, Host::Codex | Host::Antigravity)
            && super::installed(registration, settings)?
        {
            ensure!(
                self.compact_scope.is_none(),
                "{host:?} Compact is registered in multiple scopes"
            );
            self.compact_scope = Some(scope);
        }
        if host == Host::Antigravity {
            return antigravity::inspect_hooks(self, settings, scope);
        }
        self.disabled |=
            settings["disableAllHooks"] == true || settings["allowManagedHooksOnly"] == true;
        if let Some(rules) = settings["permissions"].get("deny") {
            self.collect_denies(rules)?;
        }
        self.rtk |= settings["enabledPlugins"]
            .as_object()
            .is_some_and(|plugins| {
                plugins
                    .iter()
                    .any(|(name, enabled)| enabled == true && rtk_name(name))
            });
        if let Some(hooks) = settings.get("hooks") {
            ensure!(
                hooks.is_object(),
                "Expected hooks to be an object in {file}"
            );
            if let Some(groups) = hooks.get(registration.event()) {
                for group in groups
                    .as_array()
                    .context("Expected an array of hook groups")?
                {
                    let valid_entries = if host == Host::Cursor || group.get("hooks").is_none() {
                        group["command"].is_string()
                    } else {
                        group["hooks"]
                            .as_array()
                            .is_some_and(|entries| entries.iter().all(Value::is_object))
                    };
                    ensure!(
                        group.get("matcher").is_none_or(Value::is_string) && valid_entries,
                        "Malformed hook group in {file}"
                    );
                    self.rtk |= init::competing(host, group) && init::rtk_group(group);
                }
            }
        }
        Ok(())
    }

    fn collect_denies(&mut self, rules: &Value) -> Result<()> {
        for rule in rules
            .as_array()
            .context("Expected an array of deny rules")?
        {
            self.deny.push(
                rule.as_str()
                    .context("Expected a string deny rule")?
                    .to_owned(),
            );
        }
        Ok(())
    }

    // Keep rules tool-specific. A Bash deny must not disable unrelated PowerShell calls.
    fn patterns(&self, tool: &str) -> Vec<String> {
        self.deny
            .iter()
            .filter_map(|rule| {
                let rule = rule.trim();
                if rule.eq_ignore_ascii_case(tool) || rule == "*" {
                    return Some("*".into());
                }
                if let Some((name, pattern)) =
                    rule.strip_suffix(')').and_then(|s| s.split_once('('))
                {
                    let applies = name.eq_ignore_ascii_case(tool)
                        || name == "*"
                        || (tool == "run_command" && name == "command");
                    return applies.then(|| {
                        if pattern.is_empty() {
                            "*".into()
                        } else if name == "command" && !pattern.contains([' ', '*']) {
                            format!("{pattern} *")
                        } else {
                            pattern.to_owned()
                        }
                    });
                }
                Some(rule.to_owned())
            })
            .collect()
    }
}

// During migration inspect exactly the planned contents of the selected file.
// A competing registration in another scope, TOML file or plugin still wins.
fn conflicts(host: Host, project: &Path, preview: Option<(bool, &Value)>) -> Result<Conflicts> {
    let mut result = Conflicts::default();
    let home = super::home().context("Cannot inspect user settings without HOME")?;
    if host == Host::Opencode {
        result.rtk = opencode::has_rtk(project, false)? || opencode::has_rtk(&home, true)?;
        return Ok(result);
    }
    let (user, filename) = user_file(host, &home)?;
    if !super::same_settings_path(&project.join(host.file()), &user.join(filename)) {
        result.inspect(
            project,
            host.file(),
            "project",
            host,
            preview.and_then(|(global, data)| (!global).then_some(data)),
        )?;
    }
    if host == Host::Claude {
        result.inspect(
            project,
            ".claude/settings.local.json",
            "project-local",
            host,
            None,
        )?;
    }
    result.inspect(
        &user,
        filename,
        "user",
        host,
        preview.and_then(|(global, data)| global.then_some(data)),
    )?;
    if host == Host::Antigravity {
        antigravity::inspect_config(&mut result, &home)?;
    }
    Ok(result)
}

pub(super) fn preflight(
    host: Host,
    project: &Path,
    global: bool,
    mode: Mode,
    data: &Value,
    notes: &mut Vec<String>,
) -> Result<bool> {
    let conflicts = conflicts(host, project, Some((global, data)))?;
    if let Some(scope) = conflicts.compact_scope {
        ensure!(
            mode != Mode::Install || global == (scope == "user"),
            "{host:?} Compact is already installed in the {scope} scope; do not stack rewrites"
        );
    }
    if conflicts.disabled {
        notes.push(format!(
            "{}: hooks disabled by host settings. Compact rewrites are inactive.",
            host.name()
        ));
    }
    Ok(conflicts.rtk)
}

fn rewrite_shell_command(
    command: &str,
    deny_patterns: &[String],
    extra_passthrough: &[String],
) -> RewriteOutcome {
    crate::compact::rewrite_command(command, deny_patterns, extra_passthrough)
}

fn rewritten(
    command: &str,
    conflicts: &Conflicts,
    host: Host,
    tool: &str,
    shell: &Value,
) -> Option<String> {
    let RewriteOutcome::Rewritten(proposal) =
        rewrite_shell_command(command, &conflicts.patterns(tool), &[])
    else {
        return None;
    };
    let scoped = proposal.strip_prefix(command).is_some_and(|suffix| {
        suffix.starts_with(" | & {") || suffix.starts_with(" | Out-String -Stream | & {")
    });
    if scoped && tool != "PowerShell" {
        let supported = if !shell.is_null() {
            let name = shell
                .as_str()?
                .rsplit(['/', '\\'])
                .next()?
                .to_ascii_lowercase();
            matches!(
                name.as_str(),
                "powershell" | "pwsh" | "powershell.exe" | "pwsh.exe"
            )
        } else if tool == "Bash" {
            // On Windows, Codex also labels native PowerShell calls Bash.
            cfg!(windows)
                && host == Host::Codex
                && crate::compact::rewrite::has_powershell_stage(command)
        } else {
            cfg!(windows) || crate::compact::rewrite::has_powershell_stage(command)
        };
        if !supported {
            return None;
        }
    }
    Some(proposal)
}

fn shell_rewrite(host: Host, payload: &Value, conflicts: &Conflicts) -> Option<Value> {
    let tool = payload["tool_name"].as_str()?;
    if payload["hook_event_name"] != EVENT
        || !matches!(
            (host, tool),
            (Host::Claude, "Bash" | "PowerShell")
                | (Host::Codex, "Bash" | "exec_command" | "shell")
        )
        || payload["tool_target_is_remote"] == true
        || payload["review_only"] == true
        || payload["permission_mode"] == "plan"
    {
        return None;
    }
    let mut input = payload["tool_input"].clone();
    if input["run_in_background"] == true
        || input["dangerouslyDisableSandbox"] == true
        || input["sandbox_permissions"] == "require_escalated"
    {
        return None;
    }
    let alias = tool == "exec_command" && input.get("cmd").is_some();
    if alias && input.get("command").is_some() && input["command"] != input["cmd"] {
        return None;
    }
    let original = if alias {
        &input["cmd"]
    } else {
        &input["command"]
    };
    let shell = input.get("shell").unwrap_or(&payload["shell"]);
    let command = rewritten(original.as_str()?, conflicts, host, tool, shell)?;
    if alias {
        input["cmd"] = Value::String(command.clone());
    }
    input["command"] = Value::String(command);
    Some(json!({"hookSpecificOutput": {
        "hookEventName": EVENT,
        "permissionDecision": "allow",
        "permissionDecisionReason": "Keel compact auto-rewrite",
        "updatedInput": input
    }}))
}

fn response(host: Host, payload: &Value, conflicts: &Conflicts) -> Option<Value> {
    if conflicts.disabled || conflicts.rtk {
        return None;
    }
    match host {
        Host::Claude | Host::Codex => shell_rewrite(host, payload, conflicts),
        Host::Antigravity => antigravity::rewrite(payload, conflicts),
        Host::Cursor | Host::Gemini => cursor_gemini::rewrite(host, payload, conflicts),
        Host::Opencode => None,
    }
}

fn proposal(host: Host) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return None;
    }
    let payload = strict::decode(&bytes).ok()?;
    let cwd = env::current_dir().ok()?;
    let project = match host {
        Host::Claude => env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from),
        Host::Antigravity | Host::Cursor | Host::Gemini => payload["cwd"]
            .as_str()
            .filter(|dir| !dir.is_empty())
            .or_else(|| payload["workspacePaths"][0].as_str())
            .or_else(|| payload["workspace_roots"][0].as_str())
            .map(PathBuf::from),
        _ => None,
    }
    .unwrap_or(cwd);
    local_root(&project).ok()?;
    let root = paths::select_root(&project, false, false).ok()?;
    let settings_root = if host == Host::Claude && env::var_os("CLAUDE_PROJECT_DIR").is_some() {
        &project
    } else {
        &root.path
    };
    let settings = conflicts(host, settings_root, None).ok()?;
    if matches!(host, Host::Codex | Host::Antigravity)
        && (settings.compact_scope.is_none()
            || (root.fallback && settings.compact_scope == Some("project")))
    {
        return None;
    }
    let output = serde_json::to_vec(&response(host, &payload, &settings)?).ok()?;
    (output.len() < OUTPUT_LIMIT).then_some(output)
}

pub(crate) fn emit(host: Host) {
    let output = if HOSTS.contains(&host) && !io::stdin().is_terminal() {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = sender.send(proposal(host));
            })
            .ok()
            .and_then(|_| receiver.recv_timeout(Duration::from_millis(1000)).ok())
            .flatten()
    } else {
        None
    };
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(output.as_deref().unwrap_or(b"{}"));
    let _ = stdout.write_all(b"\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook;
    use std::process::Command;

    // Setting HOME in a multithreaded Rust test process is unsafe. Re-enter
    // this one test in a subprocess with isolated home, project and overrides.
    pub(super) fn isolated(
        redirect: bool,
        test: impl FnOnce(&Path, &Path) -> Result<()>,
    ) -> Result<()> {
        let thread = std::thread::current();
        let name = thread.name().unwrap();
        const CHILD: &str = "KEEL_COMPACT_TEST_CHILD";
        if env::var(CHILD).as_deref() == Ok(name) {
            let root = env::current_dir()?;
            let home = hook::home().unwrap();
            assert_eq!(root.parent().unwrap().join("home"), home);
            return test(&root, &home);
        }
        let temp = tempfile::tempdir()?;
        let base = paths::canonicalize(temp.path())?;
        let home = base.join("home");
        let project = base.join("project");
        fs::create_dir(&home)?;
        fs::create_dir(&project)?;
        fs::create_dir(project.join(".git"))?;
        let mut command = Command::new(env::current_exe()?);
        command
            .args(["--exact", name, "--nocapture"])
            .current_dir(&project)
            .env(CHILD, name)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("KEEL_CEILING_DIRS", &base)
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME");
        if redirect {
            command
                .env("CLAUDE_CONFIG_DIR", home.join("custom-claude"))
                .env("CODEX_HOME", home.join("custom-codex"));
        }
        let output = command.output()?;
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }

    fn request(tool: &str, command: &str) -> Value {
        json!({
            "hook_event_name":EVENT,"tool_name":tool,"future_metadata":{"agent":42},
            "cwd":"unrelated spelling","tool_input":{
                "command":command,"description":"check 文","timeout":1234,"future_option":[1,"a"]
            }
        })
    }

    #[test]
    fn allow_is_paired_with_an_exact_input_change_for_both_hosts() {
        for (host, tools) in [
            (Host::Claude, &["Bash", "PowerShell"][..]),
            (Host::Codex, &["Bash", "exec_command", "shell"][..]),
        ] {
            for tool in tools {
                let payload = request(tool, "git status");
                let mut expected = payload["tool_input"].clone();
                expected["command"] = json!("keel run --compact -- git status");
                let output = response(host, &payload, &Conflicts::default()).unwrap();
                assert_eq!(
                    output,
                    json!({"hookSpecificOutput":{
                        "hookEventName":EVENT,"permissionDecision":"allow",
                        "permissionDecisionReason":"Keel compact auto-rewrite","updatedInput":expected
                    }})
                );
            }
        }
        let payload = json!({"hook_event_name": EVENT,"tool_name":"exec_command","tool_input":{"cmd":"cargo test","yield_time_ms":100}});
        let output = response(Host::Codex, &payload, &Conflicts::default()).unwrap();
        assert_eq!(
            output["hookSpecificOutput"]["updatedInput"],
            json!({"cmd":"keel run --compact -- cargo test","command":"keel run --compact -- cargo test","yield_time_ms":100})
        );
    }

    #[test]
    fn powershell_aliases_do_not_turn_bash_calls_into_script_blocks() {
        let rules = Conflicts::default();
        for host in [Host::Claude, Host::Codex] {
            for cmd in [
                "gc file.rs",
                "gci src | select -First 8",
                "rg -n word src | select -First 2",
            ] {
                assert!(response(host, &request("Bash", cmd), &rules).is_none());
            }
            assert!(
                response(host, &request("Bash", "rg -n word src | head -n 2"), &rules).is_some()
            );
        }
        assert!(response(Host::Claude, &request("PowerShell", "gc file.rs"), &rules).is_some());
        for tool in ["exec_command", "Bash", "shell"] {
            let mut data = request(tool, "Get-Content file.rs | Select-Object -First 30");
            for name in ["bash", "/bin/sh", "C:\\tools\\bash.exe", "cmd.exe"] {
                data["tool_input"]["shell"] = json!(name);
                assert!(response(Host::Codex, &data, &rules).is_none());
            }
            data["tool_input"]["shell"] = json!("C:\\Tools\\pwsh.exe");
            assert!(response(Host::Codex, &data, &rules).is_some());
        }
    }

    #[test]
    fn claude_reads_all_three_deny_sources_without_blocking_sandbox_allow_or_ask() -> Result<()> {
        isolated(true, |root, home| {
            fs::create_dir(root.join(".claude"))?;
            fs::create_dir(home.join("custom-claude"))?;
            fs::write(
                root.join(Host::Claude.file()),
                r#"{"sandbox":{"enabled":true},"permissions":{"ask":["Bash(git *)"],"allow":["PowerShell(*)"],"deny":["Bash(cargo:*)"]}}"#,
            )?;
            fs::write(
                root.join(".claude/settings.local.json"),
                r#"{"permissions":{"deny":["PowerShell(git status)"]}}"#,
            )?;
            let user = home.join("custom-claude/settings.json");
            fs::write(
                &user,
                r#"{"permissions":{"deny":["Bash(git diff *)","Read(*)"]}}"#,
            )?;
            let settings = conflicts(Host::Claude, root, None)?;
            for (tool, command, rewrite) in [
                ("Bash", "git status", true),
                ("PowerShell", "git status", false),
                ("Bash", "cargo test", false),
                ("PowerShell", "cargo test", true),
                ("Bash", "git diff", false),
                ("Bash", "git diff HEAD", false),
            ] {
                assert_eq!(
                    response(Host::Claude, &request(tool, command), &settings).is_some(),
                    rewrite,
                    "{tool} {command}"
                );
            }
            fs::write(&user, r#"{"disableAllHooks":true}"#)?;
            assert!(
                response(
                    Host::Claude,
                    &request("Bash", "git status"),
                    &conflicts(Host::Claude, root, None)?
                )
                .is_none()
            );
            Ok(())
        })
    }

    #[test]
    fn neither_denied_nor_passthrough_can_authorize_a_command() {
        for host in [Host::Claude, Host::Codex] {
            for command in [
                "rm -rf .",
                "git reset --hard",
                "git push --force",
                "keel run --compact -- git status",
                "rtk git status",
                "git add -p",
                "git status > out",
                #[cfg(windows)]
                "git status | cat",
                "git status | cat log",
                "git status && git reset --hard",
            ] {
                assert!(
                    response(host, &request("Bash", command), &Conflicts::default()).is_none(),
                    "{command}"
                );
            }
            let mut payload = request("Bash", "git status");
            payload["tool_input"]["run_in_background"] = json!(true);
            assert!(response(host, &payload, &Conflicts::default()).is_none());
            payload["tool_input"]["run_in_background"] = json!(false);
            payload["hook_event_name"] = json!("PermissionRequest");
            assert!(response(host, &payload, &Conflicts::default()).is_none());
        }
        assert_eq!(
            rewrite_shell_command("git status", &["git *".into()], &[]),
            RewriteOutcome::Denied
        );
        assert_eq!(
            rewrite_shell_command("git diff", &["keel:*".into()], &[]),
            RewriteOutcome::Denied
        );
        assert_eq!(
            rewrite_shell_command("git status", &["*".into()], &[]),
            RewriteOutcome::Denied
        );
    }

    #[test]
    fn antigravity_nested_denies_only_suppress_the_matching_command() -> Result<()> {
        isolated(false, |root, home| {
            let directory = home.join(".gemini/config");
            fs::create_dir_all(&directory)?;
            fs::write(
                directory.join("config.json"),
                r#"{"userSettings":{"enableTerminalSandbox":true,"permissionGrantsV2":{"deny":["command(git)"]}}}"#,
            )?;
            let settings = conflicts(Host::Antigravity, root, None)?;
            assert!(
                rewritten(
                    "git status",
                    &settings,
                    Host::Antigravity,
                    "run_command",
                    &Value::Null
                )
                .is_none()
            );
            assert!(
                rewritten(
                    "cargo test",
                    &settings,
                    Host::Antigravity,
                    "run_command",
                    &Value::Null
                )
                .is_some()
            );
            Ok(())
        })
    }

    #[test]
    fn antigravity_overwrites_only_the_command_and_honors_denies_and_conflicts() {
        let mut payload = json!({"hookEventName":EVENT,"workspacePaths":["one","two"],"future":true,
            "toolCall":{"name":"run_command","future":42,"args":{
                "CommandLine":"git status","Cwd":"other","SafeToAutoRun":false,"future":null}}});
        let mut settings = Conflicts::default();
        assert_eq!(
            response(Host::Antigravity, &payload, &settings),
            Some(json!({"overwrite":{"CommandLine":"keel run --compact -- git status"}}))
        );
        settings.rtk = true;
        assert!(response(Host::Antigravity, &payload, &settings).is_none());
        settings.rtk = false;
        settings.deny.push("run_command(git:*)".into());
        assert!(response(Host::Antigravity, &payload, &settings).is_none());
        payload["toolCall"]["args"]["CommandLine"] = json!("cargo test");
        payload["toolCall"]["args"]["IsDaemon"] = json!(true);
        assert!(response(Host::Antigravity, &payload, &settings).is_none());
    }

    #[test]
    fn legacy_bash_install_is_recognized_and_only_keel_moves_to_the_new_matcher() -> Result<()> {
        let registration = Registration::Compact(Host::Claude);
        let user = json!({"type":"command","command":"audit"});
        let mut data =
            json!({"hooks":{EVENT:[{"matcher":"^Bash$","hooks":[registration.entry(),user]}]}});
        assert!(hook::installed(registration, &data)?);
        assert!(!registration.has_powershell(&data));
        hook::reconcile(registration, &mut data, true)?;
        assert_eq!(
            data["hooks"][EVENT],
            json!([
                {"matcher":"^Bash$","hooks":[user]},
                {"matcher":"^(Bash|PowerShell)$","hooks":[registration.entry()]}
            ])
        );
        assert!(hook::installed(registration, &data)?);
        assert!(registration.has_powershell(&data));
        Ok(())
    }
}

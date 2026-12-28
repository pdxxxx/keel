mod antigravity;

use super::{Host, Mode, Registration, Target, strict};
use crate::paths;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

pub(super) const EVENT: &str = "PreToolUse";
pub(super) const HOSTS: [Host; 3] = [Host::Claude, Host::Codex, Host::Antigravity];
const INPUT_LIMIT: u64 = 64 * 1024;
const OUTPUT_LIMIT: usize = 16 * 1024;
const SETTINGS_LIMIT: u64 = 512 * 1024;

pub(crate) fn validate_target(target: Target, mode: Mode) -> Result<()> {
    match target.0 {
        Some(host) if HOSTS.contains(&host) => Ok(()),
        None if mode == Mode::Status => Ok(()),
        _ => bail!(
            "Unsupported compact hook target; select --host claude, codex or antigravity explicitly"
        ),
    }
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

fn shell_policy(host: Host, settings: &Value, powershell: bool) -> bool {
    if settings
        .get("disableAllHooks")
        .is_some_and(|flag| flag != false)
        || settings.get("sandbox").is_some()
        || (powershell
            && settings
                .get("allowManagedHooksOnly")
                .is_some_and(|flag| flag != false))
    {
        return true;
    }
    let Some(permissions) = settings.get("permissions") else {
        return false;
    };
    !permissions.is_object()
        || permissions.get("defaultMode").is_some_and(|mode| {
            mode != "default" && !(host == Host::Claude && mode == "bypassPermissions")
        })
        || ["allow", "ask", "deny"].iter().any(|kind| {
            permissions.get(kind).is_some_and(|rules| {
                rules.as_array().is_none_or(|rules| {
                    rules.iter().any(|rule| {
                        rule.as_str().is_none_or(|text| {
                            let text = text.trim_start();
                            text.starts_with("Bash")
                                || text.starts_with('*')
                                || (powershell && text.starts_with("PowerShell"))
                        })
                    })
                })
            })
        })
}

#[derive(Default)]
struct Conflicts {
    rtk: Option<&'static str>,
    policy: bool,
    compact_scope: Option<&'static str>,
    powershell: bool,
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

    fn inspect(&mut self, root: &Path, file: &str, scope: &'static str, host: Host) -> Result<()> {
        if host == Host::Codex {
            let config = if file == "hooks.json" {
                "config.toml"
            } else {
                ".codex/config.toml"
            };
            if let Some(bytes) = Self::read(root, config, scope)? {
                let text = std::str::from_utf8(&bytes)?;
                if text.contains(EVENT) && rtk_name(text) {
                    self.rtk = Some(scope);
                }
            }
        }
        let Some(settings) = Self::settings(root, file, scope)? else {
            return Ok(());
        };
        let registration = Registration::Compact(host);
        if (matches!(host, Host::Codex | Host::Antigravity)
            || (self.powershell && registration.has_powershell(&settings)))
            && super::installed(registration, &settings)?
        {
            ensure!(
                scope != "project-local",
                "Unexpected project-local Compact registration"
            );
            ensure!(
                self.compact_scope.is_none(),
                "{host:?} Compact is registered in multiple scopes"
            );
            self.compact_scope = Some(scope);
        }
        if host == Host::Antigravity {
            return antigravity::inspect_hooks(self, &settings, scope);
        }
        self.policy |= shell_policy(host, &settings, self.powershell);
        if settings["enabledPlugins"]
            .as_object()
            .is_some_and(|plugins| {
                plugins
                    .iter()
                    .any(|(name, enabled)| enabled == true && rtk_name(name))
            })
        {
            self.rtk = Some(scope);
        }
        if let Some(hooks) = settings.get("hooks") {
            ensure!(
                hooks.is_object(),
                "Expected hooks to be an object in {file}"
            );
            if let Some(groups) = hooks.get(EVENT) {
                let groups = groups
                    .as_array()
                    .context("Expected an array of PreToolUse groups")?;
                for group in groups {
                    let matcher = group.get("matcher");
                    if mentions_rtk(group)
                        && (shell_matcher(matcher, "Bash")
                            || (self.powershell && powershell_matcher(matcher)))
                    {
                        self.rtk = Some(scope);
                        continue;
                    }
                    ensure!(
                        group.get("matcher").is_none_or(Value::is_string)
                            && group["hooks"]
                                .as_array()
                                .is_some_and(|entries| entries.iter().all(Value::is_object)),
                        "Malformed PreToolUse group in {file}"
                    );
                }
            }
        }
        Ok(())
    }
}

fn powershell_matcher(matcher: Option<&Value>) -> bool {
    shell_matcher(matcher, "PowerShell")
        || matcher.and_then(Value::as_str).is_some_and(|pattern| {
            pattern
                .split([',', '|'])
                .any(|tool| matches!(tool.trim(), "Bash" | "PowerShell"))
        })
}

fn conflicts(host: Host, project: &Path, powershell: bool) -> Result<Conflicts> {
    let mut result = Conflicts {
        powershell,
        ..Conflicts::default()
    };
    if (host == Host::Claude && !powershell) || !super::user_settings(project, host.file())? {
        result.inspect(project, host.file(), "project", host)?;
    }
    if host == Host::Antigravity {
        let home = paths::home_dir().context("Cannot inspect user settings without HOME")?;
        result.inspect(&home, host.global_file(), "user", host)?;
        antigravity::inspect_config(&mut result, &home)?;
        return Ok(result);
    }
    let (variable, filename) = if host == Host::Claude {
        result.inspect(
            project,
            ".claude/settings.local.json",
            "project-local",
            host,
        )?;
        ("CLAUDE_CONFIG_DIR", "settings.json")
    } else {
        ("CODEX_HOME", "hooks.json")
    };
    if let Some(directory) = env::var_os(variable) {
        result.inspect(Path::new(&directory), filename, "user", host)?;
    } else {
        let home = paths::home_dir().context("Cannot inspect user settings without HOME")?;
        result.inspect(&home, host.global_file(), "user", host)?;
    }
    Ok(result)
}

pub(super) fn preflight(
    host: Host,
    project: &Path,
    global: bool,
    mode: Mode,
    powershell: bool,
    notes: &mut Vec<&'static str>,
) -> Result<()> {
    if mode == Mode::Uninstall {
        return Ok(());
    }
    let conflicts = conflicts(host, project, powershell)?;
    if let Some(scope) = conflicts.compact_scope {
        ensure!(
            mode != Mode::Install || global == (scope == "user"),
            "{host:?} Compact is already installed in the {scope} scope; do not stack rewrites"
        );
    }
    if let Some(scope) = conflicts.rtk {
        ensure!(
            mode != Mode::Install,
            "RTK shell hook detected in {scope} settings; refusing competing compact installation. Leave RTK enabled or transition manually."
        );
        notes.push(
            "RTK conflict: compact rewrites are inactive. Leave RTK alone or transition manually.",
        );
    }
    if conflicts.policy {
        notes.push(
            "Shell policy, sandbox or disabled hooks detected; compact rewrites are inactive.",
        );
    }
    Ok(())
}

fn codex_request(payload: &Value) -> bool {
    matches!(
        payload["permission_mode"].as_str(),
        Some("default" | "bypassPermissions")
    ) && ["session_id", "turn_id", "tool_use_id", "model", "cwd"]
        .iter()
        .all(|key| payload[key].as_str().is_some_and(|text| !text.is_empty()))
        && payload.get("transcript_path").is_some()
        && payload.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| match key.as_str() {
                "hook_event_name" | "tool_name" | "permission_mode" | "tool_input" => true,
                "session_id" | "turn_id" | "tool_use_id" | "model" | "cwd" | "agent_id"
                | "agent_type" => value.is_string(),
                "transcript_path" => value.is_null() || value.is_string(),
                "tool_target_is_remote" | "review_only" => value == false,
                _ => false,
            })
        })
        && payload["tool_input"]
            .as_object()
            .is_some_and(|fields| fields.len() == 1)
}

fn wrapped_command(command: &str) -> Option<String> {
    crate::compact::codex_command(command).then(|| format!("keel run --compact -- {command}"))
}

fn shell_rewrite(host: Host, mut payload: Value) -> Option<(Value, bool)> {
    if payload["hook_event_name"] != EVENT {
        return None;
    }
    let powershell = match payload["tool_name"].as_str()? {
        "Bash" => false,
        "PowerShell" if host == Host::Claude => true,
        _ => return None,
    };
    if host == Host::Codex {
        if !codex_request(&payload)
            || Path::new(payload["cwd"].as_str()?) != env::current_dir().ok()?
        {
            return None;
        }
    } else if !matches!(
        payload["permission_mode"].as_str(),
        Some("default" | "bypassPermissions")
    ) || !payload
        .as_object()?
        .iter()
        .all(|(key, value)| match key.as_str() {
            "hook_event_name" | "tool_name" | "permission_mode" | "tool_input" => true,
            "session_id" | "transcript_path" | "cwd" | "tool_use_id" | "agent_id"
            | "agent_type" | "session_name" | "prompt_id" | "scratchpad_dir" | "model" => {
                value.is_string()
            }
            "effort" => {
                value["level"].is_string()
                    && value.as_object().is_some_and(|fields| fields.len() == 1)
            }
            "context_window" => {
                value["context_window_size"].is_u64()
                    && value.as_object().is_some_and(|fields| fields.len() == 1)
            }
            _ => false,
        })
    {
        return None;
    }
    let mut input = payload.get_mut("tool_input")?.take();
    if !input
        .as_object()?
        .iter()
        .all(|(key, value)| match key.as_str() {
            "command" | "description" => value.is_string(),
            "timeout" => matches!(value.as_u64(), Some(1..=600_000)),
            "run_in_background" | "dangerouslyDisableSandbox" => value == false,
            _ => false,
        })
    {
        return None;
    }
    input["command"] = Value::String(wrapped_command(input["command"].as_str()?)?);
    let mut proposal = json!({"hookEventName": EVENT, "updatedInput": input});
    if host == Host::Codex {
        proposal["permissionDecision"] = json!("allow");
    }
    Some((json!({"hookSpecificOutput": proposal}), powershell))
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
    let (conflicts, response) = match host {
        Host::Claude | Host::Codex => {
            let (response, powershell) = shell_rewrite(host, payload)?;
            let project = if host == Host::Claude {
                env::var_os("CLAUDE_PROJECT_DIR")
                    .map(PathBuf::from)
                    .or_else(|| env::current_dir().ok())?
            } else {
                paths::select_root(&env::current_dir().ok()?, false, false)
                    .ok()?
                    .path
            };
            let conflicts = conflicts(host, &project, powershell).ok()?;
            if powershell && conflicts.compact_scope == Some("project") {
                if paths::nearest_repo(&project)? != project {
                    return None;
                }
                let marker = if project.join(".keel/config.yaml").is_file() {
                    ".keel/config.yaml"
                } else {
                    ".git"
                };
                paths::check_write(&project, &project.join(marker)).ok()?;
            }
            (conflicts, response)
        }
        Host::Antigravity => {
            let (root, response) = antigravity::rewrite(&payload)?;
            let conflicts = conflicts(host, &root.path, false).ok()?;
            if root.fallback && conflicts.compact_scope != Some("user") {
                return None;
            }
            (conflicts, response)
        }
        _ => return None,
    };
    if conflicts.rtk.is_some()
        || conflicts.policy
        || ((host != Host::Claude || conflicts.powershell) && conflicts.compact_scope.is_none())
    {
        return None;
    }
    let output = serde_json::to_vec(&response).ok()?;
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
            .and_then(|_| receiver.recv_timeout(Duration::from_millis(250)).ok())
            .flatten()
    } else {
        None
    };
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(output.as_deref().unwrap_or(b"{}"));
    let _ = stdout.write_all(b"\n");
}

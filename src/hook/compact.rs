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
pub(super) const HOSTS: [Host; 2] = [Host::Claude, Host::Codex];
const INPUT_LIMIT: u64 = 64 * 1024;
const OUTPUT_LIMIT: usize = 16 * 1024;
const SETTINGS_LIMIT: u64 = 512 * 1024;

pub(crate) fn validate_target(target: Target, mode: Mode) -> Result<()> {
    match target.0 {
        Some(host) if HOSTS.contains(&host) => Ok(()),
        None if mode == Mode::Status => Ok(()),
        _ => bail!("Unsupported compact hook target; select --host claude or codex explicitly"),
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

fn shell_matcher(matcher: Option<&Value>) -> bool {
    let Some(pattern) = matcher.and_then(Value::as_str) else {
        return true;
    };
    pattern.is_empty()
        || pattern == "*"
        || regex::RegexBuilder::new(pattern)
            .size_limit(64 * 1024)
            .build()
            .map_or(true, |pattern| pattern.is_match("Bash"))
}

fn shell_policy(settings: &Value) -> bool {
    if settings["disableAllHooks"] == true || settings.get("sandbox").is_some() {
        return true;
    }
    let Some(permissions) = settings.get("permissions") else {
        return false;
    };
    !permissions.is_object()
        || permissions
            .get("defaultMode")
            .is_some_and(|mode| mode != "default")
        || ["allow", "ask", "deny"].iter().any(|kind| {
            permissions.get(kind).is_some_and(|rules| {
                rules.as_array().is_none_or(|rules| {
                    rules.iter().any(|rule| {
                        rule.as_str().is_none_or(|text| {
                            let text = text.trim_start();
                            text.starts_with("Bash") || text.starts_with('*')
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
    codex_scope: Option<&'static str>,
}

impl Conflicts {
    fn read(root: &Path, file: &str, scope: &str) -> Result<Option<Vec<u8>>> {
        ensure!(root.is_absolute(), "Expected an absolute settings root");
        #[cfg(windows)]
        ensure!(
            matches!(root.components().next(), Some(std::path::Component::Prefix(prefix))
                if matches!(prefix.kind(), std::path::Prefix::Disk(_))),
            "Unsupported settings root"
        );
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
        let Some(bytes) = Self::read(root, file, scope)? else {
            return Ok(());
        };
        let settings = strict::decode(&bytes).with_context(|| format!("Invalid JSON in {file}"))?;
        ensure!(settings.is_object(), "Expected a JSON object in {file}");
        if host == Host::Codex && super::installed(Registration::Compact(host), &settings)? {
            ensure!(
                self.codex_scope.is_none(),
                "Codex Compact is registered in multiple scopes"
            );
            self.codex_scope = Some(scope);
        }
        self.policy |= shell_policy(&settings);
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
                    if mentions_rtk(group) && shell_matcher(group.get("matcher")) {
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

fn conflicts(host: Host, project: &Path) -> Result<Conflicts> {
    let mut result = Conflicts::default();
    if host != Host::Codex || !super::user_settings(project, host.file())? {
        result.inspect(project, host.file(), "project", host)?;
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
        result.inspect(&home, host.file(), "user", host)?;
    }
    Ok(result)
}

pub(super) fn preflight(
    host: Host,
    project: &Path,
    global: bool,
    mode: Mode,
    notes: &mut Vec<&'static str>,
) -> Result<()> {
    if mode == Mode::Uninstall {
        return Ok(());
    }
    let conflicts = conflicts(host, project)?;
    if let Some(scope) = conflicts.codex_scope {
        ensure!(
            mode != Mode::Install || global == (scope == "user"),
            "Codex Compact is already installed in the {scope} scope; do not stack rewrites"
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

fn rewrite(host: Host, bytes: &[u8]) -> Option<Vec<u8>> {
    let mut payload = strict::decode(bytes).ok()?;
    if payload["hook_event_name"] != EVENT || payload["tool_name"] != "Bash" {
        return None;
    }
    if host == Host::Codex {
        if !codex_request(&payload)
            || Path::new(payload["cwd"].as_str()?) != env::current_dir().ok()?
        {
            return None;
        }
    } else if payload["permission_mode"] != "default"
        || !payload
            .as_object()?
            .iter()
            .all(|(key, value)| match key.as_str() {
                "hook_event_name" | "tool_name" | "permission_mode" | "tool_input" => true,
                "session_id" | "transcript_path" | "cwd" | "tool_use_id" | "agent_id"
                | "agent_type" | "session_name" => value.is_string(),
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
    let command = input["command"].as_str()?;
    if host == Host::Codex {
        if !crate::compact::codex_command(command) {
            return None;
        }
    } else {
        let argv: Vec<_> = command.splitn(4, ' ').collect();
        match argv.as_slice() {
            ["git", "status"]
            | ["cargo", "build" | "test" | "check"]
            | [
                "cargo",
                "build" | "test" | "check",
                "--locked" | "--workspace" | "--all-targets",
            ] => {}
            _ => return None,
        }
    }
    input["command"] = Value::String(format!("keel run --compact -- {command}"));
    let mut proposal = json!({"hookEventName": EVENT, "updatedInput": input});
    if host == Host::Codex {
        proposal["permissionDecision"] = json!("allow");
    }
    let output = serde_json::to_vec(&json!({"hookSpecificOutput": proposal})).ok()?;
    (output.len() < OUTPUT_LIMIT).then_some(output)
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
    let output = rewrite(host, &bytes)?;
    let project = match host {
        Host::Claude => env::var_os("CLAUDE_PROJECT_DIR")
            .map(PathBuf::from)
            .or_else(|| env::current_dir().ok())?,
        Host::Codex => {
            paths::select_root(&env::current_dir().ok()?, false, false)
                .ok()?
                .path
        }
        _ => return None,
    };
    let conflicts = conflicts(host, &project).ok()?;
    (conflicts.rtk.is_none()
        && !conflicts.policy
        && (host != Host::Codex || conflicts.codex_scope.is_some()))
    .then_some(output)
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

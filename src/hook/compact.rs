use super::{Host, Mode, Target, strict};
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
pub(super) const COMMAND: &str = "keel hook emit --host claude --compact";
const INPUT_LIMIT: u64 = 64 * 1024;
const OUTPUT_LIMIT: usize = 16 * 1024;
const SETTINGS_LIMIT: u64 = 512 * 1024;

pub(crate) fn validate_target(target: Target, mode: Mode) -> Result<()> {
    match target.0 {
        Some(Host::Claude) => Ok(()),
        None if mode == Mode::Status => Ok(()),
        Some(Host::Codex) => bail!(
            "Codex compact hooks are unsupported: updatedInput requires permissionDecision=allow; Keel never grants approval"
        ),
        _ => bail!("Unsupported compact hook target; select --host claude explicitly"),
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
}

impl Conflicts {
    fn inspect(&mut self, root: &Path, file: &'static str, scope: &'static str) -> Result<()> {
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
            return Ok(());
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
        let settings = strict::decode(&bytes).with_context(|| format!("Invalid JSON in {file}"))?;
        ensure!(settings.is_object(), "Expected a JSON object in {file}");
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

fn conflicts(project: &Path) -> Result<Conflicts> {
    let mut result = Conflicts::default();
    result.inspect(project, Host::Claude.file(), "project")?;
    result.inspect(project, ".claude/settings.local.json", "project-local")?;
    if let Some(directory) = env::var_os("CLAUDE_CONFIG_DIR") {
        result.inspect(Path::new(&directory), "settings.json", "user")?;
    } else {
        let home = paths::home_dir().context("Cannot inspect Claude user settings without HOME")?;
        result.inspect(&home, Host::Claude.file(), "user")?;
    }
    Ok(result)
}

pub(super) fn preflight(project: &Path, mode: Mode, notes: &mut Vec<&'static str>) -> Result<()> {
    if mode == Mode::Uninstall {
        return Ok(());
    }
    let conflicts = conflicts(project)?;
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

fn rewrite(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut payload = strict::decode(bytes).ok()?;
    if payload["hook_event_name"] != EVENT
        || payload["tool_name"] != "Bash"
        || payload["permission_mode"] != "default"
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
    let argv: Vec<_> = input["command"].as_str()?.splitn(4, ' ').collect();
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
    input["command"] = Value::String(format!("keel run --compact -- {}", argv.join(" ")));
    let output = serde_json::to_vec(&json!({
        "hookSpecificOutput": {"hookEventName": EVENT, "updatedInput": input}
    }))
    .ok()?;
    (output.len() < OUTPUT_LIMIT).then_some(output)
}

fn proposal() -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return None;
    }
    let output = rewrite(&bytes)?;
    let project = env::var_os("CLAUDE_PROJECT_DIR")
        .map(PathBuf::from)
        .or_else(|| env::current_dir().ok())?;
    let conflicts = conflicts(&project).ok()?;
    (conflicts.rtk.is_none() && !conflicts.policy).then_some(output)
}

pub(crate) fn emit(host: Host) {
    let output = if host == Host::Claude && !io::stdin().is_terminal() {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = sender.send(proposal());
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

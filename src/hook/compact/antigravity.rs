use super::{
    Conflicts, EVENT, Host, Registration, local_root, mentions_rtk, rtk_name, shell_matcher,
};
use crate::paths;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Component, Path};

const TOOL: &str = "run_command";

pub(super) fn inspect_hooks(
    conflicts: &mut Conflicts,
    settings: &Value,
    scope: &'static str,
) -> Result<()> {
    let registration = Registration::Compact(Host::Antigravity);
    for (name, definition) in settings.as_object().context("Expected named hooks")? {
        if definition["enabled"] == false {
            conflicts.policy |= name == registration.key();
            continue;
        }
        let Some(groups) = definition.get(EVENT) else {
            continue;
        };
        ensure!(
            name == registration.key() || !registration.mentioned(groups),
            "Unexpected Antigravity Compact registration in {scope} settings"
        );
        let groups = groups
            .as_array()
            .context("Expected an array of Antigravity PreToolUse groups")?;
        for group in groups {
            ensure!(
                group.is_object() && group.get("matcher").is_none_or(Value::is_string),
                "Malformed Antigravity PreToolUse group"
            );
            if (rtk_name(name) || mentions_rtk(group)) && shell_matcher(group.get("matcher"), TOOL)
            {
                conflicts.rtk = Some(scope);
            }
        }
    }
    Ok(())
}

fn shell_rules(rules: &Value) -> bool {
    match rules {
        Value::Object(fields) => fields.values().any(shell_rules),
        Value::Array(entries) => entries.iter().any(shell_rules),
        Value::String(rule) => !["read_file(", "write_file(", "read_url(", "mcp("]
            .iter()
            .any(|prefix| rule.trim_start().starts_with(prefix)),
        _ => true,
    }
}

fn inspect_settings(conflicts: &mut Conflicts, settings: &Value) -> Result<()> {
    ensure!(settings.is_object(), "Expected Antigravity settings");
    if let Some(plugins) = settings.get("plugins") {
        let active = match plugins {
            Value::Object(entries) => entries.iter().any(|(name, plugin)| {
                rtk_name(name) && plugin != false && plugin["enabled"] != false
            }),
            _ => mentions_rtk(plugins),
        };
        if active {
            conflicts.rtk = Some("user");
        }
    }
    conflicts.policy |= ["disableAllHooks", "enableTerminalSandbox", "sandbox"]
        .iter()
        .any(|key| settings.get(key).is_some_and(|flag| flag != false))
        || [
            "permissions",
            "permissionGrants",
            "permissionGrantsV2",
            "allow",
            "ask",
            "deny",
            "commandAllowList",
            "commandDenyList",
        ]
        .iter()
        .any(|key| settings.get(key).is_some_and(shell_rules));
    Ok(())
}

pub(super) fn inspect_config(conflicts: &mut Conflicts, home: &Path) -> Result<()> {
    for file in [
        ".gemini/config/config.json",
        ".gemini/antigravity-cli/settings.json",
    ] {
        if let Some(config) = Conflicts::settings(home, file, "user")? {
            inspect_settings(conflicts, &config)?;
            if let Some(settings) = config.get("userSettings") {
                inspect_settings(conflicts, settings)?;
            }
        }
    }
    Ok(())
}

fn project(payload: &Value, args: &Value) -> Option<paths::RootSelection> {
    let workspace = match payload.get("workspacePaths") {
        Some(paths) => match paths.as_array()?.as_slice() {
            [] => None,
            [path] => Some(Path::new(path.as_str()?)),
            _ => return None,
        },
        None => None,
    };
    let cwd = payload["cwd"]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(Path::new)
        .or(workspace)?;
    local_root(cwd).ok()?;
    if cwd.parent().is_none()
        || cwd.components().any(|part| part == Component::ParentDir)
        || workspace.is_some_and(|root| !cwd.starts_with(root))
    {
        return None;
    }
    paths::check_write(cwd.ancestors().last()?, cwd).ok()?;
    if !cwd.is_dir() {
        return None;
    }
    let root = paths::select_root(cwd, false, false).ok()?;
    if workspace.is_some_and(|path| path != root.path) {
        return None;
    }
    if let Some(directory) = args.get("Cwd") {
        let directory = Path::new(directory.as_str()?);
        if directory != cwd && directory != root.path {
            return None;
        }
    }
    Some(root)
}

pub(super) fn rewrite(payload: &Value) -> Option<(paths::RootSelection, Value)> {
    let call = &payload["toolCall"];
    if payload["hookEventName"] != EVENT || call["name"] != TOOL {
        return None;
    }
    if !payload
        .as_object()?
        .iter()
        .all(|(key, value)| match key.as_str() {
            "hookEventName" | "workspacePaths" | "toolCall" => true,
            "cwd"
            | "conversationId"
            | "rootConversationId"
            | "transcriptPath"
            | "artifactDirectoryPath"
            | "modelName"
            | "lastUserInput" => value.is_string(),
            "stepIdx" => value.is_u64(),
            _ => false,
        })
        || !call
            .as_object()?
            .iter()
            .all(|(key, value)| match key.as_str() {
                "name" | "args" => true,
                "id" => value.is_string(),
                _ => false,
            })
    {
        return None;
    }
    let args = &call["args"];
    if !args
        .as_object()?
        .iter()
        .all(|(key, value)| match key.as_str() {
            "CommandLine" | "Cwd" | "toolSummary" => value.is_string(),
            "WaitMsBeforeAsync" | "NotificationTimeoutSeconds" => value.is_u64(),
            "IsDaemon" | "BypassSandbox" => value == false,
            "SafeToAutoRun" => value.is_boolean(),
            _ => false,
        })
    {
        return None;
    }
    let command = super::wrapped_command(args["CommandLine"].as_str()?)?;
    Some((
        project(payload, args)?,
        json!({"overwrite":{"CommandLine":command}}),
    ))
}

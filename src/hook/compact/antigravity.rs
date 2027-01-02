use super::{
    Conflicts, EVENT, Host, Registration, mentions_rtk, rewritten, rtk_name, shell_matcher,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

const TOOL: &str = "run_command";

pub(super) fn inspect_hooks(
    conflicts: &mut Conflicts,
    settings: &Value,
    scope: &'static str,
) -> Result<()> {
    let registration = Registration::Compact(Host::Antigravity);
    for (name, definition) in settings.as_object().context("Expected named hooks")? {
        if definition["enabled"] == false {
            conflicts.disabled |= name == registration.key();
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
            if super::init::rtk_group(group) && shell_matcher(group.get("matcher"), TOOL) {
                conflicts.rtk = true;
            }
        }
    }
    Ok(())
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
            conflicts.rtk = true;
        }
    }
    conflicts.disabled |= settings["disableAllHooks"] == true;
    for rules in [
        settings["permissions"].get("deny"),
        settings["permissionGrants"].get("deny"),
        settings["permissionGrantsV2"].get("deny"),
        settings.get("deny"),
        settings.get("commandDenyList"),
    ]
    .into_iter()
    .flatten()
    {
        conflicts.collect_denies(rules)?;
    }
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

pub(super) fn rewrite(payload: &Value, conflicts: &Conflicts) -> Option<Value> {
    let call = &payload["toolCall"];
    let args = &call["args"];
    if payload["hookEventName"] != EVENT
        || call["name"] != TOOL
        || args["IsDaemon"] == true
        || args["BypassSandbox"] == true
    {
        return None;
    }
    let command = rewritten(
        args["CommandLine"].as_str()?,
        conflicts,
        Host::Antigravity,
        TOOL,
        &args["Shell"],
    )?;
    Some(json!({"overwrite":{"CommandLine":command}}))
}

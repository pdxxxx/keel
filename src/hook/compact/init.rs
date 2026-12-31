//! Batch installation for the explicit `keel compact init` command.
use super::{EVENT, HOSTS, Host, Mode, Registration, cursor_gemini, shell_matcher, user_file};
use crate::{
    hook::{self, Change, Report},
    paths,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, path::Path};

pub struct InitOptions {
    pub global: bool,
    pub hosts: Option<Vec<Host>>,
    pub dry_run: bool,
    pub status: bool,
    pub uninstall: bool,
    pub replace_rtk: bool,
}

impl Default for InitOptions {
    fn default() -> Self {
        Self {
            global: true,
            hosts: None,
            dry_run: false,
            status: false,
            uninstall: false,
            replace_rtk: false,
        }
    }
}

pub type InitReport = Report;

fn detected(home: &Path, host: Host) -> Result<bool> {
    let dir = |file: &str| home.join(file).is_dir();
    Ok(match host {
        Host::Claude | Host::Codex => {
            let (root, file) = user_file(host, home)?;
            root.join(file).parent().is_some_and(Path::is_dir)
                || home
                    .join(host.global_file())
                    .parent()
                    .is_some_and(Path::is_dir)
        }
        Host::Antigravity => dir(".gemini/config") || dir(".gemini/antigravity"),
        Host::Opencode => dir(".config/opencode") || dir(".local/share/opencode"),
        Host::Cursor => dir(".cursor"),
        Host::Gemini => home.join(".gemini/settings.json").is_file() || dir(".gemini/tmp"),
    })
}

// WAVE2_WIRE: the compact init CLI lives in src/cli.rs.
#[cfg_attr(not(test), allow(dead_code))]
pub fn run_init(root: &Path, explicit_root: bool, opts: &InitOptions) -> Result<InitReport> {
    ensure!(
        !(opts.status && opts.uninstall),
        "Choose either --status or --uninstall"
    );
    let mode = if opts.status {
        Mode::Status
    } else if opts.uninstall {
        Mode::Uninstall
    } else {
        Mode::Install
    };
    ensure!(
        !opts.replace_rtk || mode == Mode::Install,
        "--replace-rtk is only valid for installation"
    );
    let scope = hook::scope(root, explicit_root, opts.global, mode != Mode::Status)?;
    let mut report = Report {
        global: opts.global,
        dry_run: opts.dry_run,
        ..Report::default()
    };
    // A local project need not have host configuration directories yet.
    let mut hosts = Vec::new();
    if let Some(selected) = &opts.hosts {
        for &host in selected {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
    } else {
        for host in HOSTS {
            if !opts.global || detected(&scope.path, host)? {
                hosts.push(host);
            }
        }
    }
    if hosts.is_empty() {
        report.notes.push(
            "No supported hosts detected. Use --host all or --host <name> to select explicitly."
                .into(),
        );
        return Ok(report);
    }
    let project = if opts.global && mode != Mode::Uninstall {
        paths::select_root(root, explicit_root, false)?.path
    } else {
        scope.path.clone()
    };
    hook::configure_selected(
        &scope,
        &hosts,
        mode,
        Some(&project),
        Some(opts),
        &mut report,
    )?;
    Ok(report)
}

pub(super) fn competing(host: Host, group: &Value) -> bool {
    let matches = |tool| shell_matcher(group.get("matcher"), tool);
    match host {
        Host::Claude => matches("Bash") || matches("PowerShell"),
        Host::Codex => matches("Bash") || matches("exec_command") || matches("shell"),
        Host::Antigravity => matches("run_command"),
        Host::Gemini => matches(cursor_gemini::GEMINI_TOOL) || matches("shell"),
        Host::Cursor => true, // Cursor matchers filter command text.
        Host::Opencode => false,
    }
}

fn first_word(command: &str) -> Option<(&str, &str)> {
    let command = command.trim_start();
    match command.chars().next()? {
        quote @ ('\'' | '"') => command[1..].split_once(quote),
        _ => Some(
            command
                .split_once(char::is_whitespace)
                .unwrap_or((command, "")),
        ),
    }
}

// Match a command or a known hook script. A name, an example in an argument
// or a sibling hook mentioning RTK is not permission to delete a user entry.
fn rtk_entry(entry: &Value) -> bool {
    let Some(command) = entry["command"].as_str() else {
        return false;
    };
    if entry.get("type").is_some_and(|kind| kind != "command")
        || command.contains(['|', '&', ';', '\n', '\r', '>', '<', '\x60'])
    {
        return false;
    }
    let Some((program, rest)) = first_word(command) else {
        return false;
    };
    let basename = |s: &str| {
        s.rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let executable = basename(program);
    let script = |name: &str| {
        matches!(
            name,
            "rtk-rewrite.sh" | "rtk-rewrite.ps1" | "rtk-hook.sh" | "rtk.sh"
        )
    };
    match executable.strip_suffix(".exe").unwrap_or(&executable) {
        "rtk" => matches!(
            rest.split_ascii_whitespace().next(),
            Some("hook" | "rewrite") | None
        ),
        "sh" | "bash" | "powershell" | "pwsh" => {
            let rest = rest.trim_start().trim_start_matches("-File ");
            first_word(rest).is_some_and(|(arg, _)| script(&basename(arg)))
        }
        other => script(other),
    }
}

pub(super) fn rtk_group(group: &Value) -> bool {
    // A compound hook may also run user commands. Detect it but never strip it.
    let competing = |entry: &Value| {
        rtk_entry(entry)
            || entry["command"].as_str().is_some_and(|cmd| {
                cmd.split(['|', '&', ';', '\n']).any(|part| {
                    let part = part.trim_start();
                    part.starts_with("rtk hook ") || part.starts_with("rtk rewrite")
                })
            })
    };
    competing(group)
        || group["hooks"]
            .as_array()
            .is_some_and(|entries| entries.iter().any(competing))
}

fn strip_event(host: Host, hooks: &mut Value, event: &str) -> bool {
    let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    groups.retain_mut(|group| {
        if !competing(host, group) {
            return true;
        }
        if let Some(entries) = group.get_mut("hooks").and_then(Value::as_array_mut) {
            let before = entries.len();
            entries.retain(|entry| !rtk_entry(entry));
            changed |= before != entries.len();
            before == 0 || !entries.is_empty()
        } else {
            let remove = rtk_entry(group);
            changed |= remove;
            !remove
        }
    });
    if changed && groups.is_empty() {
        hooks.as_object_mut().unwrap().remove(event);
    }
    changed
}

pub(in crate::hook) fn remove_rtk(host: Host, data: &mut Value) -> bool {
    if host == Host::Antigravity {
        let mut changed = false;
        if let Some(definitions) = data.as_object_mut() {
            definitions.retain(|_, definition| {
                if definition["enabled"] == false || !strip_event(host, definition, EVENT) {
                    return true;
                }
                changed = true;
                !definition.as_object().is_some_and(|map| map.is_empty())
            });
        }
        return changed;
    }
    let event = Registration::Compact(host).event();
    data.get_mut("hooks")
        .is_some_and(|hooks| strip_event(host, hooks, event))
}

pub(in crate::hook) fn backup(change: &Change, dry_run: bool) -> Result<String> {
    let before = change
        .before
        .as_deref()
        .context("Missing original RTK configuration")?;
    let path = change
        .root
        .join(format!("{}.pre-keel-rtk.bak", change.file));
    paths::check_write(&change.root, &path)?;
    if path.try_exists()? {
        ensure!(
            fs::read(&path)? == before,
            "Refusing to overwrite a different RTK backup at {}",
            paths::display(&path)
        );
    } else if !dry_run {
        paths::write_bytes(&path, before, false)?;
        ensure!(fs::read(&path)? == before, "RTK backup verification failed");
    }
    Ok(paths::display(&path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{
        Target,
        compact::{tests::isolated, validate_target},
    };
    use serde_json::json;

    #[test]
    fn fresh_home_then_all_six_detected_and_reversible() -> Result<()> {
        isolated(false, |root, home| {
            let mut opts = InitOptions::default();
            let empty = run_init(root, false, &opts)?;
            assert!(empty.targets.is_empty());
            assert!(empty.notes[0].contains("--host all"));
            assert_eq!(fs::read_dir(home)?.count(), 0);
            for dir in [
                ".claude",
                ".codex",
                ".gemini/antigravity",
                ".local/share/opencode",
                ".cursor",
            ] {
                fs::create_dir_all(home.join(dir))?;
            }
            opts.dry_run = true;
            assert_eq!(run_init(root, false, &opts)?.created.len(), 5);
            fs::create_dir(home.join(".gemini/tmp"))?;
            let preview = run_init(root, false, &opts)?;
            assert_eq!(preview.created.len(), 6);
            assert!(
                HOSTS
                    .iter()
                    .all(|host| !home.join(host.global_file()).exists())
            );
            opts.dry_run = false;
            assert_eq!(run_init(root, false, &opts)?.created.len(), 6);
            opts.status = true;
            let status = run_init(root, false, &opts)?;
            assert_eq!(status.targets.len(), 6);
            assert!(status.targets.iter().all(|row| row.installed));
            assert_eq!(status.targets[0].powershell, Some(true));
            opts.status = false;
            assert_eq!(run_init(root, false, &opts)?.skipped.len(), 6);
            opts.uninstall = true;
            assert_eq!(run_init(root, false, &opts)?.removed.len(), 6);
            assert!(
                HOSTS
                    .iter()
                    .all(|host| !home.join(host.global_file()).exists())
            );
            Ok(())
        })
    }

    #[test]
    fn redirected_directories_are_both_detected_and_edited() -> Result<()> {
        isolated(true, |root, home| {
            for dir in ["custom-claude", "custom-codex"] {
                fs::create_dir(home.join(dir))?;
            }
            let mut opts = InitOptions::default();
            let report = run_init(root, false, &opts)?;
            assert_eq!(report.targets.len(), 2);
            assert!(home.join("custom-claude/settings.json").is_file());
            assert!(home.join("custom-codex/hooks.json").is_file());
            assert!(!home.join(".claude").exists() && !home.join(".codex").exists());
            opts.uninstall = true;
            opts.hosts = Some(vec![Host::Codex, Host::Codex]);
            assert_eq!(run_init(root, false, &opts)?.targets.len(), 1);
            assert!(home.join("custom-claude/settings.json").is_file());
            assert!(!home.join("custom-codex/hooks.json").exists());
            Ok(())
        })
    }

    #[test]
    fn default_conflict_skip_then_preview_and_byte_exact_swap() -> Result<()> {
        isolated(false, |root, home| {
            fs::create_dir(home.join(".claude"))?;
            fs::create_dir(home.join(".cursor"))?;
            let path = home.join(Host::Claude.global_file());
            let backup = home.join(".claude/settings.json.pre-keel-rtk.bak");
            let user = json!({"command":"echo rtk hook claude","timeout":9});
            let data = json!({"theme":"dark","hooks":{
                "PreToolUse":[
                    {"matcher":"Bash","hooks":[{"type":"command","command":"rtk hook claude"},user]},
                    {"matcher":"Write","hooks":[{"command":"rtk rewrite"}]}
                ],"Stop":[{"command":"rtk report"}]
            }});
            let raw = format!("  {data}\r\n");
            fs::write(&path, &raw)?;
            let mut opts = InitOptions::default();
            let report = run_init(root, false, &opts)?;
            assert_eq!(report.skipped, [Host::Claude.global_file()]);
            assert!(
                report
                    .notes
                    .iter()
                    .any(|note| note.contains("--replace-rtk"))
            );
            assert!(home.join(Host::Cursor.global_file()).is_file());
            assert_eq!(fs::read_to_string(&path)?, raw);
            opts.replace_rtk = true;
            opts.dry_run = true;
            let preview = run_init(root, false, &opts)?;
            assert_eq!(preview.backups, [paths::display(&backup)]);
            assert_eq!(fs::read_to_string(&path)?, raw);
            assert!(!backup.exists());
            opts.dry_run = false;
            let switched = run_init(root, false, &opts)?;
            assert_eq!(switched.updated, [Host::Claude.global_file()]);
            assert_eq!(fs::read_to_string(&backup)?, raw);
            let mut expected = data;
            expected["hooks"][EVENT][0]["hooks"] = json!([user]);
            hook::reconcile(Registration::Compact(Host::Claude), &mut expected, true)?;
            assert_eq!(
                serde_json::from_slice::<Value>(&fs::read(&path)?)?,
                expected
            );
            assert!(run_init(root, false, &opts)?.backups.is_empty());
            assert_eq!(fs::read_to_string(&backup)?, raw);
            Ok(())
        })
    }

    #[test]
    fn external_rtk_and_different_backup_are_never_overwritten() -> Result<()> {
        isolated(false, |root, home| {
            let local = root.join(".claude/settings.local.json");
            let user = home.join(Host::Claude.global_file());
            let backup = home.join(".claude/settings.json.pre-keel-rtk.bak");
            let raw = r#"{"hooks":{"PreToolUse":[{"matcher":"^PowerShell$","hooks":[{"command":"rtk rewrite"}]}]}}"#;
            fs::create_dir(home.join(".claude"))?;
            fs::create_dir(root.join(".claude"))?;
            fs::write(&user, raw)?;
            fs::write(&local, raw)?;
            let opts = InitOptions {
                replace_rtk: true,
                ..InitOptions::default()
            };
            assert_eq!(run_init(root, false, &opts)?.skipped.len(), 1);
            assert!(!backup.exists());
            assert_eq!(fs::read_to_string(&local)?, raw);
            fs::write(&local, "{}")?;
            fs::write(&backup, "keep")?;
            assert!(run_init(root, false, &opts).is_err());
            assert_eq!(fs::read_to_string(&backup)?, "keep");
            assert_eq!(fs::read_to_string(&user)?, raw);
            Ok(())
        })
    }

    #[test]
    fn compound_hooks_and_external_plugins_survive_explicit_replacement() -> Result<()> {
        isolated(false, |root, home| {
            let cursor = home.join(Host::Cursor.global_file());
            fs::create_dir_all(cursor.parent().unwrap())?;
            let data = json!({"version":1,"hooks":{"beforeShellExecution":[
                {"command":"rtk hook cursor && audit"}
            ]}});
            fs::write(&cursor, data.to_string())?;
            let plugin = home
                .join(Host::Opencode.global_file())
                .with_file_name("rtk.ts");
            fs::create_dir_all(plugin.parent().unwrap())?;
            fs::write(&plugin, "// independent plugin")?;
            let opts = InitOptions {
                hosts: Some(vec![Host::Cursor, Host::Opencode, Host::Gemini]),
                replace_rtk: true,
                ..InitOptions::default()
            };
            let report = run_init(root, true, &opts)?;
            assert_eq!(
                report.skipped,
                [Host::Cursor.global_file(), Host::Opencode.global_file()]
            );
            assert_eq!(report.created, [Host::Gemini.global_file()]);
            assert!(report.backups.is_empty());
            assert_eq!(fs::read_to_string(cursor)?, data.to_string());
            assert_eq!(fs::read_to_string(plugin)?, "// independent plugin");
            assert!(!rtk_entry(
                &json!({"command":"bash user.sh /path/rtk-rewrite.sh"})
            ));
            Ok(())
        })
    }

    #[test]
    fn remove_only_competing_hooks_across_all_json_shapes() {
        for (host, mut settings) in [
            (
                Host::Codex,
                json!({"hooks":{"PreToolUse":[{"matcher":"^Bash$","hooks":[{"command":"\"C:\\tools\\rtk.exe\" rewrite"},{"command":"audit"}]}]}}),
            ),
            (
                Host::Cursor,
                json!({"version":1,"hooks":{"beforeShellExecution":[{"command":"rtk hook cursor"},{"command":"audit"}]}}),
            ),
            (
                Host::Gemini,
                json!({"hooks":{"BeforeTool":[{"matcher":"run_shell_command","hooks":[{"command":"rtk hook gemini"},{"command":"audit"}]}]}}),
            ),
            (
                Host::Antigravity,
                json!({"custom":{"PreToolUse":[{"matcher":"run_command","hooks":[{"command":"rtk rewrite"},{"command":"audit"}]}]}}),
            ),
            (
                Host::Claude,
                json!({"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"command":"bash \"$HOME/.claude/hooks/rtk-rewrite.sh\""},{"command":"audit"}]}]}}),
            ),
        ] {
            assert!(remove_rtk(host, &mut settings), "{host:?}");
            assert!(settings.to_string().contains("audit"));
            assert!(!settings.to_string().contains("rtk"));
            assert!(!remove_rtk(host, &mut settings));
        }
    }

    #[test]
    fn all_targets_preserve_reminder_count_and_do_not_partially_write_on_bad_plugin() -> Result<()>
    {
        isolated(false, |root, _| {
            let selection = hook::scope(root, true, false, true)?;
            let all = Target(None);
            for mode in [Mode::Install, Mode::Status, Mode::Uninstall] {
                validate_target(all, mode)?;
            }
            assert_eq!(
                hook::configure(&selection, all, false, Mode::Status, false, None)?
                    .targets
                    .len(),
                5
            );
            let opts = InitOptions {
                global: false,
                ..InitOptions::default()
            };
            let report = run_init(root, true, &opts)?;
            assert_eq!(report.created.len(), 6);
            let run = |mode| hook::configure(&selection, all, false, mode, false, Some(root));
            assert_eq!(run(Mode::Status)?.targets.len(), 6);
            assert_eq!(run(Mode::Uninstall)?.removed.len(), 6);
            fs::write(root.join(Host::Opencode.file()), "// user")?;
            assert!(run(Mode::Install).is_err());
            assert!(!root.join(Host::Claude.file()).exists());
            assert_eq!(
                fs::read_to_string(root.join(Host::Opencode.file()))?,
                "// user"
            );
            Ok(())
        })
    }
}

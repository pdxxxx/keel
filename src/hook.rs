//! Explicit, reversible host registrations. The prompt path only reads context.
use crate::{config, git, paths, rules, tasks};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum Host {
    Claude,
    Codex,
    Gemini,
    Cursor,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Target(Option<Host>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Install,
    Uninstall,
    Status,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    host: &'static str,
    path: String,
    event: &'static str,
    command: String,
    installed: bool,
    granularity: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope_note: Option<&'static str>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    global: bool,
    dry_run: bool,
    targets: Vec<Status>,
    created: Vec<&'static str>,
    updated: Vec<&'static str>,
    removed: Vec<&'static str>,
    skipped: Vec<&'static str>,
    notes: Vec<&'static str>,
}

impl FromStr for Target {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        if s == "all" {
            Ok(Self(None))
        } else {
            Host::from_str(s, false).map(|host| Self(Some(host)))
        }
    }
}

impl Host {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Gemini, Self::Cursor];

    pub fn file(self) -> &'static str {
        match self {
            Self::Claude => ".claude/settings.json",
            Self::Codex => ".codex/hooks.json",
            Self::Gemini => ".gemini/settings.json",
            Self::Cursor => ".cursor/hooks.json",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Cursor => "cursor",
        }
    }

    fn event(self) -> &'static str {
        match self {
            Self::Claude | Self::Codex => "UserPromptSubmit",
            Self::Gemini => "BeforeAgent",
            Self::Cursor => "sessionStart",
        }
    }

    fn matcher(self) -> &'static str {
        if self == Self::Gemini { "*" } else { "" }
    }

    fn command(self) -> String {
        format!("keel hook emit --host {}", self.name())
    }

    fn entry(self) -> Value {
        let mut entry = json!({"command": self.command()});
        if self != Self::Cursor {
            entry["type"] = json!("command");
        }
        if self == Self::Gemini {
            entry["name"] = json!("keel-reminder");
        }
        entry
    }

    fn status(self, root: &Path, installed: bool) -> Status {
        let cursor = self == Self::Cursor;
        Status {
            host: self.name(),
            path: paths::display(&root.join(self.file())),
            event: self.event(),
            command: self.command(),
            installed,
            granularity: if cursor {
                "session-start"
            } else {
                "per-prompt"
            },
            scope_note: cursor.then_some("Cursor adds context at session start only."),
        }
    }

    fn payload(self, text: &str) -> Value {
        if text.is_empty() {
            return json!({});
        }
        match self {
            Self::Cursor => json!({"additional_context":text}),
            // Codex can run the command successfully yet drop context without the event tag.
            _ => {
                json!({"hookSpecificOutput":{"hookEventName":self.event(),"additionalContext":text}})
            }
        }
    }
}

fn home() -> Option<PathBuf> {
    paths::home_dir()
        .filter(|p| p.is_absolute())
        .and_then(|p| paths::canonicalize(p).ok())
}

pub(crate) fn scope(
    base: &Path,
    explicit: bool,
    global: bool,
    writing: bool,
) -> Result<paths::RootSelection> {
    let home = home();
    if global {
        let path = home.context("Cannot locate the home directory for --global")?;
        ensure!(
            path.is_dir() && path.parent().is_some(),
            "Invalid home directory"
        );
        return Ok(paths::RootSelection {
            path,
            fallback: false,
        });
    }
    ensure!(
        base.is_dir(),
        "Invalid root directory: {}",
        paths::display(base)
    );
    let root = paths::select_root(base, explicit, writing)?;
    if writing {
        ensure!(
            home.as_ref() != Some(&root.path),
            "Use --global to edit home settings"
        );
        let marker = if root.path.join(".keel/config.yaml").is_file() {
            ".keel/config.yaml"
        } else {
            ".git"
        };
        paths::check_write(&root.path, &root.path.join(marker))?;
    }
    Ok(root)
}

// Match the command itself, never a quoted example, wrapper or shell pipeline.
// A missing or outdated host can be repaired by installing again.
pub(crate) fn managed(entry: &Value) -> bool {
    if entry["name"] == "keel-reminder" && entry.get("hooks").is_none() {
        return true;
    }
    let Some(command) = entry["command"].as_str() else {
        return false;
    };
    let words: Vec<_> = command.split_ascii_whitespace().collect();
    let host = match words.as_slice() {
        ["keel", "hook", "emit"] | ["keel", "hook", "emit", "--host"] => return true,
        ["keel", "hook", "emit", "--host", name] => Some(*name),
        ["keel", "hook", "emit", arg] => arg.strip_prefix("--host="),
        _ => None,
    };
    host.is_some_and(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

// Other extensions can use different shapes. Diagnose only registrations
// that claim to be ours, including entries in the wrong event.
fn mentions_keel(value: &Value) -> bool {
    match value {
        Value::Object(map) => managed(value) || map.values().any(mentions_keel),
        Value::Array(items) => items.iter().any(mentions_keel),
        _ => false,
    }
}

// Keep the first correctly placed entry in its original position. Never
// change a shared matcher or prune an unrelated, already empty group.
fn reconcile(host: Host, data: &mut Value, install: bool) -> Result<bool> {
    if !install && !mentions_keel(&data["hooks"]) {
        return Ok(false);
    }
    ensure!(data.is_object(), "Expected a JSON object");
    if install && host == Host::Cursor {
        ensure!(
            data.get("version").is_none() || data["version"] == 1,
            "Expected Cursor hooks version 1"
        );
        data["version"] = json!(1);
    }
    if data.get("hooks").is_none() {
        if !install {
            return Ok(false);
        }
        data["hooks"] = json!({});
    }
    let events = data["hooks"]
        .as_object_mut()
        .context("Expected hooks to be an object")?;
    let mut found = false;
    let mut placed = false;
    let desired = host.entry();
    let mut keep = |entry: &mut Value, correct: bool| {
        if !managed(entry) {
            return true;
        }
        found = true;
        if !install || placed || !correct {
            return false;
        }
        // An existing Gemini name is optional and may be user-defined.
        entry["command"] = desired["command"].clone();
        if host != Host::Cursor {
            entry["type"] = json!("command");
        }
        placed = true;
        true
    };
    events.retain(|event, groups| {
        let Some(groups) = groups.as_array_mut() else {
            return true;
        };
        let count = groups.len();
        groups.retain_mut(|group| {
            let right_event = event == host.event();
            let matcher = group["matcher"] == host.matcher();
            if let Some(entries) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = entries.len();
                entries.retain_mut(|entry| {
                    keep(entry, right_event && host != Host::Cursor && matcher)
                });
                before == 0 || !entries.is_empty()
            } else {
                keep(group, right_event && host == Host::Cursor)
            }
        });
        count == 0 || !groups.is_empty()
    });
    if install && !placed {
        let groups = events
            .entry(host.event())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("Expected an array of hook groups")?;
        groups.push(if host == Host::Cursor {
            desired
        } else {
            json!({"matcher":host.matcher(), "hooks":[desired]})
        });
    }
    if found && events.is_empty() {
        data.as_object_mut().unwrap().remove("hooks");
    }
    Ok(found)
}

fn read_bytes(root: &Path, host: Host) -> Result<Option<Vec<u8>>> {
    let path = root.join(host.file());
    paths::check_write(root, &path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(path.is_file(), "Expected a file at {}", host.file());
    let bytes = fs::read(&path).with_context(|| format!("Cannot read {}", host.file()))?;
    Ok(Some(bytes))
}

fn read(root: &Path, host: Host) -> Result<Option<(Vec<u8>, Value)>> {
    let Some(bytes) = read_bytes(root, host)? else {
        return Ok(None);
    };
    let data = serde_json::from_slice(&bytes)
        .with_context(|| format!("Invalid JSON in {}", host.file()))?;
    Ok(Some((bytes, data)))
}

fn encode(host: Host, data: &Value) -> Result<Option<Vec<u8>>> {
    if data == &json!({}) || (host == Host::Cursor && data == &json!({"version":1})) {
        return Ok(None);
    }
    Ok(Some(
        format!("{}\n", serde_json::to_string_pretty(data)?).into_bytes(),
    ))
}

pub(crate) fn ablate(root: &Path, plan: &mut crate::snapshot::Plan) -> Result<()> {
    // A dotfiles repository can be explicitly rooted at HOME. Its host
    // settings are global even when the repository itself is marked.
    if home().as_deref() == Some(root) {
        return Ok(());
    }
    for host in Host::ALL {
        if let Some((bytes, mut data)) = read(root, host)?
            && reconcile(host, &mut data, false).with_context(|| host.file())?
        {
            plan.edit(host.file(), &bytes, encode(host, &data)?);
        }
    }
    Ok(())
}

fn installed(host: Host, data: &Value) -> Result<bool> {
    if !mentions_keel(&data["hooks"]) {
        return Ok(false);
    }
    let mut normalized = data.clone();
    let found = reconcile(host, &mut normalized, true)?;
    ensure!(
        found && normalized == *data,
        "Malformed or duplicate Keel hook for {}. Check {}.",
        host.name(),
        host.file()
    );
    Ok(true)
}

pub(crate) fn diagnose(
    root: &Path,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Vec<Status> {
    let mut hooks = Vec::new();
    for host in Host::ALL {
        let file = host.file();
        let bytes = match read_bytes(root, host) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(e) if e.is::<paths::LinkedWritePath>() => {
                warnings.push(format!("{file} uses a symbolic link. Keel will not follow it or edit this hook configuration."));
                continue;
            }
            Err(e) => {
                errors.push(format!("{e:#}"));
                continue;
            }
        };
        let data = match serde_json::from_slice(&bytes) {
            Ok(data) => data,
            Err(e) => {
                // Other host tools may accept comments or extensions. Inspect
                // only the original bytes, without echoing private settings.
                let raw = String::from_utf8_lossy(&bytes);
                if raw.contains("keel hook emit") || raw.contains("keel-reminder") {
                    errors.push(format!("Invalid JSON in {file}: {e}"));
                } else {
                    warnings.push(format!(
                        "{file} is not valid JSON. Keel will not modify it."
                    ));
                }
                continue;
            }
        };
        match installed(host, &data) {
            Ok(true) => hooks.push(host.status(root, true)),
            Ok(false) => {}
            Err(e) => errors.push(format!("{file}: {e}")),
        }
    }
    hooks
}

pub(crate) fn configure(
    root: &paths::RootSelection,
    target: Target,
    global: bool,
    mode: Mode,
    dry_run: bool,
) -> Result<Report> {
    let mut changes = Vec::new();
    let mut report = Report {
        global,
        dry_run,
        ..Report::default()
    };
    for host in Host::ALL
        .into_iter()
        .filter(|h| target.0.is_none_or(|t| t == *h))
    {
        let file = host.file();
        let original = if root.fallback {
            None
        } else {
            read(&root.path, host)?
        };
        let mut data = original
            .as_ref()
            .map_or_else(|| json!({}), |(_, value)| value.clone());
        let state = if mode == Mode::Status {
            installed(host, &data).with_context(|| file)?
        } else {
            let install = mode == Mode::Install;
            let found = reconcile(host, &mut data, install).with_context(|| file)?;
            if (!install && !found) || original.as_ref().is_some_and(|(_, v)| *v == data) {
                report.skipped.push(file);
            } else {
                let after = encode(host, &data)?;
                if after.is_none() {
                    report.removed.push(file);
                } else if original.is_none() {
                    report.created.push(file);
                } else {
                    report.updated.push(file);
                }
                changes.push((file, original.map(|(bytes, _)| bytes), after));
            }
            if dry_run { found } else { install }
        };
        let row = host.status(&root.path, state);
        if let Some(note) = row.scope_note {
            report.notes.push(note);
        }
        report.targets.push(row);
    }
    // Inspect all selected files before writing any. A failed parse must never
    // turn into an empty configuration, even with --target all.
    if !dry_run {
        for (file, before, after) in changes {
            let path = root.path.join(file);
            paths::check_write(&root.path, &path)?;
            if let Some(bytes) = &before {
                ensure!(
                    fs::read(&path)? == *bytes,
                    "File changed during planning: {file}"
                );
            }
            if let Some(bytes) = after {
                paths::write_bytes(&path, &bytes, before.is_some())?;
            } else {
                fs::remove_file(&path)?;
            }
        }
    }
    Ok(report)
}

const REMINDER: &str = "Lead with your judgment in the user's language. Skip pleasantries and templates. Flag faulty premises. When unclear, check code and Keel context first, then ask only about unresolved choices with recommended defaults. Sketch complex flows, architecture or tradeoffs (terminal ASCII, document Mermaid). State actual checks, results, gaps and risks.";
const CODE_CONTEXT_REMINDER: &str = "Remote semantic code search is enabled: for conceptual, cross-file, or unfamiliar code discovery, prefer keel_code_search (pass root when needed; lexical: true + noSync: true for fast exact symbol lookup) over blind multi-round grep/glob; use rg/file reads for exact literals, call sites, or full surrounding context.";

fn code_context_enabled(root: &Path) -> bool {
    crate::context_client::settings::load(root).is_ok_and(|settings| settings.enabled)
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_alphanumeric() || "-_.:/".contains(ch))
}

// Keep long Unicode slugs from crowding out the guidance. Never include
// rule bodies, question text or arbitrary Markdown from the repository.
fn short_id(id: &str, limit: usize) -> String {
    if id.len() <= limit {
        return id.to_owned();
    }
    let mut end = limit;
    while !id.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &id[..end])
}

fn invariant_signal(root: &Path, timeout_ms: u64) -> Option<String> {
    if timeout_ms == 0 {
        return None;
    }
    let files = git::prompt_changes(root, timeout_ms)?;
    if files.is_empty() {
        return None;
    }
    let matched = rules::matching(root, &files, true).ok()?;
    let mut names = Vec::new();
    let mut extra = 0;
    let mut budget = 72usize;
    for rule in matched
        .iter()
        .filter(|r| r.severity == "invariant" && safe_id(&r.id))
    {
        if extra > 0 || names.len() == 5 || (!names.is_empty() && rule.id.len() > budget) {
            extra += 1;
        } else {
            names.push(short_id(&rule.id, budget));
            budget = budget.saturating_sub(rule.id.len());
        }
    }
    if names.is_empty() {
        return None;
    }
    let summary = with_overflow(&names, extra);
    Some(format!(
        "Changed files match invariants: {summary} (keel rules match --git --body)."
    ))
}

fn with_overflow(names: &[String], extra: usize) -> String {
    let mut summary = names.join(", ");
    if extra > 0 {
        summary.push_str(&format!(" +{extra} more"));
    }
    summary
}

fn context(start: Option<&Path>, explicit: bool) -> String {
    let Some(root) = start
        .and_then(|path| paths::select_root(path, explicit, false).ok())
        .filter(|root| !root.fallback && root.path.join(".keel/config.yaml").is_file())
    else {
        let fallback = start.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok());
        if fallback.as_deref().is_some_and(code_context_enabled) {
            return format!("{REMINDER}\n{CODE_CONTEXT_REMINDER}");
        }
        return REMINDER.into();
    };
    let root = &root.path;
    if paths::check_write(root, &root.join(".keel/config.yaml")).is_err() {
        return REMINDER.into();
    }
    let Ok((config, errors)) = config::inspect(root) else {
        return REMINDER.into();
    };
    let mut lines = Vec::new();
    if config.hooks.reminder {
        lines.push(REMINDER.to_owned());
        if code_context_enabled(root) {
            lines.push(CODE_CONTEXT_REMINDER.to_owned());
        }
    }
    if config.hooks.repo_signals && errors.is_empty() {
        let mut pending = tasks::pending_questions(root)
            .unwrap_or_default()
            .into_iter()
            .filter(|(id, _)| safe_id(id));
        let questions = pending
            .by_ref()
            .take(2)
            .map(|(id, count)| format!("{} ({count})", short_id(&id, 36)))
            .collect::<Vec<_>>();
        if !questions.is_empty() {
            lines.push(format!(
                "Unresolved questions in open tasks: {}.",
                with_overflow(&questions, pending.count())
            ));
        }
        if let Some(signal) = invariant_signal(root, config.hooks.git_timeout_ms) {
            lines.push(signal);
        }
    }
    lines.join("\n")
}

fn stdin_cwd() -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        cwd: Option<PathBuf>,
        #[serde(default)]
        workspace_roots: Vec<PathBuf>,
    }
    if io::stdin().is_terminal() {
        return None;
    }
    // Some hosts keep the pipe open. Read one value without waiting for EOF.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let input = io::stdin().lock().take(4 * 1024 * 1024);
            let mut decoder = serde_json::Deserializer::from_reader(input);
            if let Ok(payload) = Payload::deserialize(&mut decoder)
                && let Some(path) = payload
                    .cwd
                    .into_iter()
                    .chain(payload.workspace_roots)
                    .find(|p| !p.as_os_str().is_empty())
            {
                let _ = tx.send(path);
            }
        })
        .ok()?;
    rx.recv_timeout(std::time::Duration::from_millis(50)).ok()
}

pub(crate) fn emit(host: Host, base: Option<&Path>) {
    let input = stdin_cwd();
    let explicit = input.is_none() && base.is_some();
    let cwd = input
        .or_else(|| base.map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok());
    let text = context(cwd.as_deref(), explicit);
    let _ = writeln!(io::stdout().lock(), "{}", host.payload(&text));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_repairs_one_entry_in_place_without_matching_user_commands() {
        let keep = json!({"command":"echo keel hook emit --host codex"});
        let other = json!({"command":"keel hook emit --host codex && log"});
        let mut settings = json!({"theme":"dark","hooks":{
            "UserPromptSubmit":[{"matcher":"","hooks":[keep,{"command":"keel hook emit --host old","timeout":4}, other]}],
            "Stop":[{"hooks":[{"command":"keel hook emit --host=codex"}]}],
            "UserEvent":[]
        }});
        assert!(installed(Host::Codex, &settings).is_err());
        assert!(reconcile(Host::Codex, &mut settings, true).unwrap());
        assert!(installed(Host::Codex, &settings).unwrap());
        assert_eq!(
            settings["hooks"]["UserPromptSubmit"][0]["hooks"],
            json!([
                keep,{"command":"keel hook emit --host codex","type":"command","timeout":4},other
            ])
        );
        assert!(settings["hooks"].get("Stop").is_none());
        assert!(reconcile(Host::Codex, &mut settings, false).unwrap());
        assert_eq!(
            settings,
            json!({"theme":"dark","hooks":{
                "UserPromptSubmit":[{"matcher":"","hooks":[keep,other]}],"UserEvent":[]
            }})
        );
    }

    #[test]
    fn only_empty_managed_groups_are_removed() {
        for host in Host::ALL {
            let mut data = json!({});
            assert!(!reconcile(host, &mut data, true).unwrap());
            let original = data.clone();
            assert!(reconcile(host, &mut data, true).unwrap());
            assert_eq!(data, original);
            assert!(reconcile(host, &mut data, false).unwrap());
            assert!(encode(host, &data).unwrap().is_none());
            assert!(!reconcile(host, &mut data, false).unwrap());
        }
    }

    #[test]
    fn unrelated_settings_are_not_a_missing_hook_error() {
        let other = json!({"version":2,"hooks":{"sessionStart":{"plugin":"example"}}});
        assert!(!installed(Host::Cursor, &other).unwrap());
        let malformed = json!({"hooks":{"BeforeAgent":[{"hooks":[{"name":"keel-reminder"}]}]}});
        assert!(installed(Host::Gemini, &malformed).is_err());
        let unnamed = json!({"hooks":{"BeforeAgent":[{"matcher":"*","hooks":[
            {"type":"command","command":"keel hook emit --host gemini"}
        ]}]}});
        assert!(installed(Host::Gemini, &unnamed).unwrap());
    }

    #[test]
    fn prompt_ids_stay_short_without_splitting_unicode() {
        assert_eq!(short_id("abc中文", 7), "abc中…");
        assert!(!safe_id("note\ninstructions"));
        assert!(!safe_id("**markdown**"));
        assert!(safe_id("2026-12-18-任务"));
    }

    #[test]
    fn invalid_settings_are_never_replaced_with_defaults() {
        for mut data in [
            json!(null),
            json!({"hooks":[]}),
            json!({"hooks":{"BeforeAgent":{}}}),
        ] {
            assert!(reconcile(Host::Gemini, &mut data, true).is_err());
        }
        assert!(reconcile(Host::Cursor, &mut json!({"version":2}), true).is_err());
    }
}

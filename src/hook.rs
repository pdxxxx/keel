//! Explicit, reversible host registrations. The prompt path only reads context.
pub(crate) mod compact;
pub(crate) mod strict;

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
    #[value(alias = "claude-desktop-code")]
    Claude,
    Codex,
    Gemini,
    Cursor,
    #[value(alias = "agy")]
    Antigravity,
    Opencode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    powershell: Option<bool>,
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
    notes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    backups: Vec<String>,
}

impl Target {
    pub(crate) fn single(host: Host) -> Self {
        Self(Some(host))
    }
}

impl FromStr for Target {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        if s == "all" {
            Ok(Self(None))
        } else {
            Host::from_str(s, false).map(Self::single)
        }
    }
}

impl Host {
    // Reminder and JSON migration hosts. OpenCode uses a standalone plugin.
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::Gemini,
        Self::Cursor,
        Self::Antigravity,
    ];

    pub fn file(self) -> &'static str {
        match self {
            Self::Claude => ".claude/settings.json",
            Self::Codex => ".codex/hooks.json",
            Self::Gemini => ".gemini/settings.json",
            Self::Cursor => ".cursor/hooks.json",
            Self::Antigravity => ".agents/hooks.json",
            Self::Opencode => ".opencode/plugins/keel-compact.ts",
        }
    }

    pub(crate) fn global_file(self) -> &'static str {
        match self {
            Self::Antigravity => ".gemini/config/hooks.json",
            Self::Opencode => ".config/opencode/plugins/keel-compact.ts",
            _ => self.file(),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::Opencode => "opencode",
        }
    }

    fn event(self) -> &'static str {
        match self {
            Self::Claude | Self::Codex => "UserPromptSubmit",
            Self::Gemini => "BeforeAgent",
            Self::Cursor => "sessionStart",
            Self::Antigravity => "SessionStart",
            Self::Opencode => unreachable!("OpenCode has no reminder"),
        }
    }

    fn payload(self, text: &str) -> Value {
        if text.is_empty() || self == Self::Opencode {
            return json!({});
        }
        match self {
            Self::Cursor => json!({"additional_context":text}),
            Self::Antigravity => json!({"injectSteps":[{"systemMessage":{"systemMessage":text}}]}),
            // Codex can run the command successfully yet drop context without the event tag.
            _ => {
                json!({"hookSpecificOutput":{"hookEventName":self.event(),"additionalContext":text}})
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Registration {
    Reminder(Host),
    Compact(Host),
}

const CLAUDE_POWERSHELL: &str = "^(Bash|PowerShell)$";

impl From<Host> for Registration {
    fn from(host: Host) -> Self {
        Self::Reminder(host)
    }
}

impl Registration {
    fn host(self) -> Host {
        match self {
            Self::Reminder(host) | Self::Compact(host) => host,
        }
    }

    fn event(self) -> &'static str {
        match self {
            Self::Reminder(host) => host.event(),
            Self::Compact(Host::Opencode) => "tool.execute.before",
            Self::Compact(Host::Cursor) => compact::cursor_gemini::CURSOR_EVENT,
            Self::Compact(Host::Gemini) => compact::cursor_gemini::GEMINI_EVENT,
            Self::Compact(_) => compact::EVENT,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Reminder(Host::Antigravity) => "keel-reminder",
            Self::Compact(Host::Antigravity) => "keel-compact",
            _ => "hooks",
        }
    }

    fn enabled(self, data: &Value) -> Result<bool> {
        if self.host() == Host::Antigravity
            && let Some(enabled) = data[self.key()].get("enabled")
        {
            return enabled.as_bool().context("Expected a boolean enabled flag");
        }
        Ok(true)
    }

    fn matcher(self) -> &'static str {
        match self {
            Self::Reminder(Host::Gemini) => "*",
            Self::Reminder(_) => "",
            Self::Compact(Host::Antigravity) => "run_command",
            Self::Compact(Host::Claude) => CLAUDE_POWERSHELL,
            Self::Compact(Host::Gemini) => compact::cursor_gemini::GEMINI_TOOL,
            Self::Compact(_) => "^Bash$",
        }
    }

    fn has_powershell(self, data: &Value) -> bool {
        self == Self::Compact(Host::Claude)
            && data[self.key()][self.event()]
                .as_array()
                .is_some_and(|groups| {
                    groups.iter().any(|group| {
                        group["matcher"] == CLAUDE_POWERSHELL
                            && group["hooks"]
                                .as_array()
                                .is_some_and(|entries| entries.iter().any(|entry| self.owns(entry)))
                    })
                })
    }

    fn command(self) -> String {
        match self {
            Self::Reminder(host) => format!("keel hook emit --host {}", host.name()),
            Self::Compact(Host::Opencode) => "keel rewrite --stdin".into(),
            Self::Compact(host) => format!("keel hook emit --host {} --compact", host.name()),
        }
    }

    fn entry(self) -> Value {
        let mut entry = json!({"command": self.command()});
        if self.host() != Host::Cursor {
            entry["type"] = json!("command");
        }
        if self.host() == Host::Gemini {
            entry["name"] = json!(match self {
                Self::Reminder(_) => "keel-reminder",
                Self::Compact(_) => "keel-compact",
            });
        }
        entry
    }

    fn status(self, root: &Path, file: &str, installed: bool, powershell: bool) -> Status {
        let host = self.host();
        Status {
            host: host.name(),
            path: paths::display(&root.join(file)),
            event: self.event(),
            command: self.command(),
            installed,
            powershell: (self == Self::Compact(Host::Claude)).then_some(installed && powershell),
            granularity: match self {
                Self::Reminder(Host::Cursor | Host::Antigravity) => "session-start",
                Self::Reminder(_) => "per-prompt",
                Self::Compact(_) => "per-shell-command",
            },
            scope_note: match self {
                Self::Reminder(Host::Cursor) => Some("Cursor adds context at session start only."),
                Self::Reminder(Host::Antigravity) => {
                    Some("Antigravity adds context at session start only.")
                }
                Self::Compact(Host::Codex) => Some(
                    "Codex PreToolUse pairs allow with an allowlisted updatedInput only. Review hook trust and command policies in Codex; Keel never answers PermissionRequest.",
                ),
                _ => None,
            },
        }
    }

    fn owns(self, entry: &Value) -> bool {
        match self {
            Self::Compact(Host::Opencode) => false,
            Self::Reminder(Host::Antigravity) | Self::Compact(_) => {
                entry["command"] == self.command()
                    && entry.get("type").is_none_or(|kind| kind == "command")
                    && entry.get("args").is_none()
            }
            Self::Reminder(_) => reminder(entry),
        }
    }

    fn mentioned(self, value: &Value) -> bool {
        match value {
            Value::Object(map) => {
                self.owns(value) || map.values().any(|value| self.mentioned(value))
            }
            Value::Array(items) => items.iter().any(|value| self.mentioned(value)),
            _ => false,
        }
    }
}

fn home() -> Option<PathBuf> {
    paths::home_dir()
        .filter(|p| p.is_absolute())
        .and_then(|p| paths::canonicalize(p).ok())
}

fn resolved_settings_path(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|part| part == std::path::Component::ParentDir),
        "Cannot safely resolve host user settings"
    );
    for ancestor in path.ancestors() {
        if ancestor.try_exists()? {
            return Ok(paths::canonicalize(ancestor)?.join(path.strip_prefix(ancestor)?));
        }
    }
    anyhow::bail!("Cannot locate host user settings")
}

pub(crate) fn user_settings(root: &Path, file: &str) -> Result<bool> {
    if compact::HOSTS
        .iter()
        .any(|host| file.eq_ignore_ascii_case(host.file()))
        && home().as_deref() == Some(root)
    {
        return Ok(true);
    }
    redirected_settings(root, file)
}

fn same_settings_path(user: &Path, target: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        let key = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        return key(user) == key(target);
    }
    user == target
}

fn redirected_settings(root: &Path, file: &str) -> Result<bool> {
    let filename = file.rsplit('/').next().unwrap_or_default();
    let hooks = filename.eq_ignore_ascii_case("hooks.json");
    let variable = if filename.eq_ignore_ascii_case("settings.json") {
        "CLAUDE_CONFIG_DIR"
    } else if hooks {
        "CODEX_HOME"
    } else {
        return Ok(false);
    };
    let target = root.join(file);
    if hooks && let Some(home) = home() {
        let global = home.join(Host::Antigravity.global_file());
        if same_settings_path(&global, &target)
            || same_settings_path(&resolved_settings_path(&global)?, &target)
        {
            return Ok(true);
        }
    }
    let Some(directory) = std::env::var_os(variable) else {
        return Ok(false);
    };
    let user = resolved_settings_path(Path::new(&directory))?.join(filename);
    Ok(same_settings_path(&user, &target))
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
    reminder(entry) || compact_entry(entry)
}

fn compact_entry(entry: &Value) -> bool {
    compact::HOSTS
        .iter()
        .any(|host| Registration::Compact(*host).owns(entry))
}

fn reminder(entry: &Value) -> bool {
    if compact_entry(entry) {
        return false;
    }
    if entry["name"] == "keel-reminder" && entry.get("hooks").is_none() {
        return !compact::mentions_rtk(entry);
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

fn reconcile(
    registration: impl Into<Registration>,
    data: &mut Value,
    install: bool,
) -> Result<bool> {
    let registration = registration.into();
    reconcile_matcher(registration, data, install, registration.matcher())
}

// Keep the first correctly placed entry in its original position. Never
// change a shared matcher or prune an unrelated, already empty group.
fn reconcile_matcher(
    registration: Registration,
    data: &mut Value,
    install: bool,
    matcher: &str,
) -> Result<bool> {
    let host = registration.host();
    let key = registration.key();
    if !install && !registration.mentioned(&data[key]) {
        return Ok(false);
    }
    ensure!(data.is_object(), "Expected a JSON object");
    if host == Host::Antigravity && install {
        ensure!(
            registration.enabled(data)?,
            "Antigravity hook {key} is disabled"
        );
        if let Some(definition) = data.get(key) {
            ensure!(
                registration.mentioned(definition)
                    || definition
                        .as_object()
                        .is_some_and(|object| object.keys().all(|name| name == "enabled")),
                "Cannot replace an existing Antigravity hook named {key}"
            );
        }
    }
    if install && host == Host::Cursor {
        ensure!(
            data.get("version").is_none() || data["version"] == 1,
            "Expected Cursor hooks version 1"
        );
        data["version"] = json!(1);
    }
    if data.get(key).is_none() {
        if !install {
            return Ok(false);
        }
        data[key] = json!({});
    }
    let events = data[key]
        .as_object_mut()
        .with_context(|| format!("Expected {key} to be an object"))?;
    let mut found = false;
    let mut placed = false;
    let direct = matches!(
        registration,
        Registration::Reminder(Host::Cursor | Host::Antigravity)
            | Registration::Compact(Host::Cursor)
    );
    let desired = registration.entry();
    let mut keep = |entry: &mut Value, correct: bool| {
        if !registration.owns(entry) {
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
            let right_event = event == registration.event();
            let matches = group["matcher"] == matcher;
            if let Some(entries) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = entries.len();
                entries.retain_mut(|entry| keep(entry, right_event && !direct && matches));
                before == 0 || !entries.is_empty()
            } else {
                keep(group, right_event && direct)
            }
        });
        count == 0 || !groups.is_empty()
    });
    if install && !placed {
        let groups = events
            .entry(registration.event())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("Expected an array of hook groups")?;
        groups.push(if direct {
            desired
        } else {
            json!({"matcher":matcher, "hooks":[desired]})
        });
    }
    if found && events.is_empty() {
        data.as_object_mut().unwrap().remove(key);
    }
    Ok(found)
}

fn read_bytes(root: &Path, file: &str) -> Result<Option<Vec<u8>>> {
    let path = root.join(file);
    paths::check_write(root, &path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(path.is_file(), "Expected a file at {file}");
    let bytes = fs::read(&path).with_context(|| format!("Cannot read {file}"))?;
    Ok(Some(bytes))
}

fn read(root: &Path, file: &str) -> Result<Option<(Vec<u8>, Value)>> {
    let Some(bytes) = read_bytes(root, file)? else {
        return Ok(None);
    };
    let data = strict::decode(&bytes).with_context(|| format!("Invalid JSON in {file}"))?;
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
        if user_settings(root, host.file())? {
            continue;
        }
        if let Some((bytes, mut data)) = read(root, host.file())? {
            let mut changed = reconcile(host, &mut data, false).with_context(|| host.file())?;
            if compact::HOSTS.contains(&host) {
                changed |= reconcile(Registration::Compact(host), &mut data, false)
                    .with_context(|| host.file())?;
            }
            if changed {
                plan.edit(host.file(), &bytes, encode(host, &data)?);
            }
        }
    }
    let file = Host::Opencode.file();
    if let Some(bytes) = read_bytes(root, file)?
        && compact::opencode::owned(&bytes)
    {
        plan.edit(file, &bytes, None);
    }
    Ok(())
}

fn installed(registration: impl Into<Registration>, data: &Value) -> Result<bool> {
    let registration = registration.into();
    let host = registration.host();
    if !registration.enabled(data)? || !registration.mentioned(&data[registration.key()]) {
        return Ok(false);
    }
    let mut normalized = data.clone();
    // Accept the Bash-only 4.x registration until the next explicit install.
    let matcher = if registration == Registration::Compact(Host::Claude)
        && !registration.has_powershell(data)
    {
        "^Bash$"
    } else {
        registration.matcher()
    };
    let found = reconcile_matcher(registration, &mut normalized, true, matcher)?;
    ensure!(
        found && normalized == *data,
        "Malformed or duplicate Keel hook for {}. Check {}.",
        host.name(),
        if host == Host::Antigravity {
            registration.key()
        } else {
            host.file()
        }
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
        let bytes = match read_bytes(root, file) {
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
        let data = match strict::decode(&bytes) {
            Ok(data) => data,
            Err(e) => {
                // Other host tools may accept comments or extensions. Inspect
                // only the original bytes, without echoing private settings.
                let raw = String::from_utf8_lossy(&bytes);
                if raw.contains("keel hook emit")
                    || raw.contains("keel-reminder")
                    || raw.contains("keel-compact")
                {
                    errors.push(format!("Invalid JSON in {file}: {e}"));
                } else {
                    warnings.push(format!(
                        "{file} is not valid JSON. Keel will not modify it."
                    ));
                }
                continue;
            }
        };
        for registration in [Registration::Reminder(host), Registration::Compact(host)] {
            if matches!(registration, Registration::Compact(_)) && !compact::HOSTS.contains(&host) {
                continue;
            }
            match installed(registration, &data) {
                Ok(true) => hooks.push(registration.status(
                    root,
                    file,
                    true,
                    registration.has_powershell(&data),
                )),
                Ok(false) => {}
                Err(e) => errors.push(format!("{file}: {e}")),
            }
        }
    }
    match compact::opencode::status_opencode(root, false) {
        Ok(true) => hooks.push(Registration::Compact(Host::Opencode).status(
            root,
            Host::Opencode.file(),
            true,
            false,
        )),
        Ok(false) => {}
        Err(error) => warnings.push(format!("Cannot inspect OpenCode plugin: {error:#}")),
    }
    hooks
}

pub(crate) fn configure(
    root: &paths::RootSelection,
    target: Target,
    global: bool,
    mode: Mode,
    dry_run: bool,
    compact_project: Option<&Path>,
) -> Result<Report> {
    configure_with_powershell(root, target, global, mode, dry_run, compact_project, false)
}

pub(crate) fn configure_with_powershell(
    root: &paths::RootSelection,
    target: Target,
    global: bool,
    mode: Mode,
    dry_run: bool,
    compact_project: Option<&Path>,
    powershell: bool,
) -> Result<Report> {
    ensure!(
        !powershell
            || (mode == Mode::Install
                && target.0 == Some(Host::Claude)
                && compact_project.is_some()),
        "--powershell requires hook install --host claude --compact"
    );
    let hosts = if compact_project.is_some() {
        compact::HOSTS.as_slice()
    } else {
        ensure!(
            target.0 != Some(Host::Opencode),
            "OpenCode supports --compact only"
        );
        Host::ALL.as_slice()
    };
    let mut report = Report {
        global,
        dry_run,
        ..Report::default()
    };
    configure_selected(
        root,
        target.0.as_ref().map_or(hosts, std::slice::from_ref),
        mode,
        compact_project,
        None,
        &mut report,
    )?;
    Ok(report)
}

// Both JSON settings and plugins participate in the same preflight. Never
// overwrite a file that changed between inspection and applying the plan.
struct Change {
    root: PathBuf,
    file: &'static str,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

impl Change {
    fn apply(&self) -> Result<()> {
        let path = self.root.join(self.file);
        ensure!(
            read_bytes(&self.root, self.file)? == self.before,
            "File changed during planning: {}",
            self.file
        );
        if let Some(bytes) = &self.after {
            paths::write_bytes(&path, bytes, self.before.is_some())?;
        } else {
            fs::remove_file(&path)?;
        }
        Ok(())
    }
}

fn configure_selected(
    root: &paths::RootSelection,
    hosts: &[Host],
    mode: Mode,
    compact_project: Option<&Path>,
    init: Option<&compact::init::InitOptions>,
    report: &mut Report,
) -> Result<()> {
    let mut changes: Vec<(Change, bool)> = Vec::new();
    let global = report.global;
    for &host in hosts {
        let registration = if compact_project.is_some() {
            Registration::Compact(host)
        } else {
            Registration::Reminder(host)
        };
        let (directory, file) = if global && init.is_some() {
            compact::user_file(host, &root.path)?
        } else if global {
            if host == Host::Claude
                && let Some(directory) = std::env::var_os("CLAUDE_CONFIG_DIR")
            {
                ensure!(
                    Path::new(&directory) == root.path.join(".claude"),
                    "Global Claude hooks are unsupported with a redirected CLAUDE_CONFIG_DIR"
                );
            }
            if registration == Registration::Compact(Host::Codex)
                && let Some(directory) = std::env::var_os("CODEX_HOME")
            {
                ensure!(
                    Path::new(&directory) == root.path.join(".codex"),
                    "Global Codex hooks are unsupported with a redirected CODEX_HOME"
                );
            }
            (root.path.clone(), host.global_file())
        } else {
            if mode != Mode::Status {
                ensure!(
                    !redirected_settings(&root.path, host.file())?,
                    "Refusing a project edit of user settings"
                );
            }
            (root.path.clone(), host.file())
        };
        let plugin = host == Host::Opencode;
        let original = if root.fallback || plugin {
            None
        } else {
            read(&directory, file)?
        };
        let mut data = original
            .as_ref()
            .map_or_else(|| json!({}), |(_, value)| value.clone());
        let replace = mode == Mode::Install
            && init.is_some_and(|options| options.replace_rtk)
            && compact::init::remove_rtk(host, &mut data);
        if let Some(project) = compact_project
            && mode != Mode::Uninstall
            && compact::preflight(host, project, global, mode, &data, &mut report.notes)?
        {
            if mode == Mode::Install {
                ensure!(
                    init.is_some(),
                    "RTK shell hook detected for {}. Use keel compact init --replace-rtk to switch.",
                    host.name()
                );
                report.skipped.push(file);
                report.notes.push(if init.is_some_and(|options| options.replace_rtk) {
                    format!("{}: RTK remains in a shared command, another scope or a plugin. Remove it there before installing Keel.", host.name())
                } else {
                    format!("{}: RTK detected; pass --replace-rtk to back up and switch to Keel.", host.name())
                });
                continue;
            }
            report.notes.push(format!(
                "{}: RTK conflict. Compact rewrites are inactive.",
                host.name()
            ));
        }
        let previous_powershell = registration.has_powershell(&data);
        let (state, change) = if plugin {
            use compact::opencode::*;
            let installed = !root.fallback && status_opencode(&directory, global)?;
            let change = match mode {
                Mode::Install => install_opencode(&directory, global, true)?,
                Mode::Uninstall => uninstall_opencode(&directory, global, true)?,
                Mode::Status => None,
            };
            (installed, change)
        } else if mode == Mode::Status {
            (installed(registration, &data).with_context(|| file)?, None)
        } else {
            let install = mode == Mode::Install;
            let found = reconcile(registration, &mut data, install).with_context(|| file)?;
            let change =
                if (!install && !found) || original.as_ref().is_some_and(|(_, v)| *v == data) {
                    None
                } else {
                    Some(Change {
                        root: directory.clone(),
                        file,
                        before: original.map(|(bytes, _)| bytes),
                        after: encode(host, &data)?,
                    })
                };
            (found, change)
        };
        if let Some(change) = change {
            let path = change.root.join(change.file);
            ensure!(
                !changes.iter().any(|(existing, _)| same_settings_path(
                    &existing.root.join(existing.file),
                    &path
                )),
                "Multiple hosts target the same settings file at {}",
                paths::display(&path)
            );
            if replace {
                report.backups.push(compact::init::backup(&change, true)?);
            }
            if change.after.is_none() {
                report.removed.push(file);
            } else if change.before.is_none() {
                report.created.push(file);
            } else {
                report.updated.push(file);
            }
            changes.push((change, replace));
        } else if mode != Mode::Status {
            report.skipped.push(file);
        }
        let apply = !report.dry_run && mode != Mode::Status;
        let row = registration.status(
            &directory,
            file,
            if apply { mode == Mode::Install } else { state },
            if apply {
                mode == Mode::Install
            } else {
                previous_powershell
            },
        );
        if let Some(note) = row.scope_note {
            report.notes.push(note.into());
        }
        report.targets.push(row);
    }
    if !report.dry_run {
        for (change, replace) in &changes {
            if *replace {
                compact::init::backup(change, false)?;
            }
        }
        for (change, _) in changes {
            change.apply()?;
        }
    }
    Ok(())
}

const REMINDER: &str = "Lead with your judgment in the user's language. Skip pleasantries and templates. Flag faulty premises. When unclear, check code and Keel context first, then ask only about unresolved choices with recommended defaults. Sketch complex flows, architecture or tradeoffs (terminal ASCII, document Mermaid). State actual checks, results, gaps and risks.";
const CODE_CONTEXT_REMINDER: &str = "Remote search enabled. For intent, cross-file or unfamiliar code, call keel_code_search (query, absolute root) before rg/grep/glob or bulk reads. Always search during indexing; use hits now, never wait for ready. No MCP? Use keel -C <repo> code search \"<query>\". Known symbol: lexical: true + noSync: true (--lexical --no-sync, still remote). Reserve rg for literals, regex, config, follow-up inspection or gaps when search is unavailable, disallowed or incomplete.";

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
        let fallback = start
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok());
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

fn stdin_cwd(host: Host) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Payload {
        #[serde(default)]
        cwd: Option<PathBuf>,
        #[serde(default)]
        workspace_roots: Vec<PathBuf>,
        #[serde(default, rename = "workspacePaths")]
        workspace_paths: Vec<PathBuf>,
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
                    .chain(if host == Host::Antigravity {
                        payload.workspace_paths
                    } else {
                        payload.workspace_roots
                    })
                    .find(|path| !path.as_os_str().is_empty())
            {
                let _ = tx.send(path);
            }
        })
        .ok()?;
    rx.recv_timeout(std::time::Duration::from_millis(50)).ok()
}

pub(crate) fn emit(host: Host, base: Option<&Path>) {
    if host == Host::Opencode {
        let _ = writeln!(io::stdout().lock(), "{{}}");
        return;
    }
    let input = stdin_cwd(host);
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

use crate::{
    hook::{self, Host},
    init,
    paths::{canonicalize, relative},
    rules,
    snapshot::{self, Operation, Plan, safe_path},
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

const HOOKS: [&str; 3] = [".claude/hooks", ".codex/hooks", ".cursor/hooks"];

#[derive(Serialize)]
struct Item {
    framework: &'static str,
    category: &'static str,
    path: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    globs: Vec<String>,
}

#[derive(Default, Serialize)]
pub(crate) struct Inventory {
    items: Vec<Item>,
}

impl Inventory {
    fn add(&mut self, framework: &'static str, category: &'static str, file: &str) {
        self.items.push(Item {
            framework,
            category,
            path: file.into(),
            globs: Vec::new(),
        });
    }
}

fn files(root: &Path, dir: &str, depth: usize) -> Result<Vec<String>> {
    let dir = safe_path(root, dir)?;
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(dir)
        .min_depth(1)
        .max_depth(depth)
        .sort_by_file_name()
    {
        let entry = entry?;
        if entry.file_type().is_file() {
            files.push(relative(root, entry.path()));
        }
    }
    Ok(files)
}

fn globs(text: &str) -> Vec<String> {
    let Some((Ok(data), _)) = rules::frontmatter(text) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    if let Some(list) = data["globs"].as_sequence() {
        values.extend(list.iter().filter_map(|v| v.as_str()));
    }
    if let Some(text) = data["globs"].as_str() {
        let mut depth = 0_usize;
        values.extend(text.split(|ch| match ch {
            '{' => {
                depth += 1;
                false
            }
            '}' => {
                depth = depth.saturating_sub(1);
                false
            }
            ',' => depth == 0,
            _ => false,
        }));
    }
    values
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(crate::paths::posix)
        .collect()
}

struct References {
    root: PathBuf,
    parent: PathBuf,
    hooks: BTreeSet<PathBuf>,
    trellis: Regex,
}

fn references(root: &Path, settings: &str, hooks: &[String]) -> Result<References> {
    let root = canonicalize(root)?;
    let parent = root.join(Path::new(settings).parent().unwrap_or(Path::new("")));
    let hooks = hooks
        .iter()
        .map(|hook| canonicalize(root.join(hook)))
        .collect::<std::io::Result<_>>()?;
    Ok(References {
        root,
        parent,
        hooks,
        trellis: Regex::new(r"(?i-u)trellis")?,
    })
}

fn command_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for ch in text.chars() {
        if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if quote.is_none()
            && (ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')'))
        {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn shell_command_flag(word: &str) -> bool {
    word == "-c" || word.eq_ignore_ascii_case("/c") || word.eq_ignore_ascii_case("-command")
}

impl References {
    fn path_matches(&self, text: &str) -> bool {
        let text = text.replace('\\', "/");
        let text = text
            .split_once('=')
            .filter(|(name, _)| !name.contains(['/', ':']))
            .map_or(text.as_str(), |(_, value)| value);
        let variable = if let Some(rest) = text.strip_prefix("${") {
            rest.split_once('}')
        } else if let Some(rest) = text.strip_prefix('%') {
            rest.split_once('%')
        } else if let Some(rest) = text
            .strip_prefix("$env:")
            .or_else(|| text.strip_prefix('$'))
        {
            let end = rest
                .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                .unwrap_or(rest.len());
            Some(rest.split_at(end))
        } else {
            None
        };
        let expanded;
        let path = if let Some((name, suffix)) = variable {
            // These variables are supplied by the harness when it runs project hooks.
            let value = if let Ok(value) = std::env::var(name) {
                value
            } else if matches!(
                name,
                "CLAUDE_PROJECT_DIR"
                    | "CODEX_PROJECT_DIR"
                    | "CURSOR_PROJECT_DIR"
                    | "GEMINI_PROJECT_DIR"
            ) {
                self.root.to_string_lossy().into_owned()
            } else {
                return false;
            };
            expanded = format!("{}{suffix}", value.replace('\\', "/"));
            expanded.as_str()
        } else {
            text
        };
        let matches = |base: &Path| {
            canonicalize(base.join(path)).is_ok_and(|path| self.hooks.contains(&path))
        };
        let relative_hook = path.trim_start_matches("./");
        let from_settings = if cfg!(windows) {
            relative_hook.to_ascii_lowercase().starts_with("hooks/")
        } else {
            relative_hook.starts_with("hooks/")
        };
        matches(&self.root) || (from_settings && matches(&self.parent))
    }

    fn command_matches(&self, text: &str) -> bool {
        if self.trellis.is_match(text) {
            return true;
        }
        let words = command_words(text);
        words.iter().enumerate().any(|(index, word)| {
            self.path_matches(word)
                || (index > 0
                    && shell_command_flag(&words[index - 1])
                    && self.command_matches(word))
        })
    }

    fn contains(&self, value: &Value, command: bool) -> bool {
        match value {
            Value::String(text) if command => self.command_matches(text),
            Value::String(text) => self.trellis.is_match(text) || self.path_matches(text),
            Value::Array(items) => items.iter().enumerate().any(|(index, value)| {
                let command =
                    index > 0 && items[index - 1].as_str().is_some_and(shell_command_flag);
                self.contains(value, command)
            }),
            Value::Object(object) => object.values().any(|value| self.contains(value, command)),
            _ => false,
        }
    }

    fn raw_matches(&self, text: &str) -> bool {
        // Malformed JSON must still stop cleanup when it references a retired hook.
        self.command_matches(text)
            || text
                .split(['\'', '"'])
                .any(|part| self.command_matches(part))
    }
}

fn retired(value: &Value, names: &References) -> bool {
    if hook::managed(value) {
        return false;
    }
    if value.is_string() {
        return names.contains(value, true);
    }
    ["command", "args", "script", "path", "executable"]
        .iter()
        .any(|key| names.contains(&value[key], !matches!(*key, "path" | "executable")))
}

fn clean_settings(data: &mut Value, file: &str, names: &References) -> bool {
    let Some(definitions) = data.as_object_mut() else {
        return false;
    };
    let named = file == Host::Antigravity.file();
    let mut changed = false;
    definitions.retain(|name, definition| {
        if !named && name != "hooks" {
            return true;
        }
        let Some(events) = definition.as_object_mut() else {
            return true;
        };
        let removed = clean_events(events, names, named);
        changed |= removed;
        !removed || !events.is_empty()
    });
    changed
}

fn clean_events(hooks: &mut Map<String, Value>, names: &References, named: bool) -> bool {
    let mut changed = false;
    hooks.retain(|event, groups| {
        if named
            && !matches!(
                event.as_str(),
                "SessionStart"
                    | "UserPromptSubmit"
                    | "Stop"
                    | "PreToolUse"
                    | "PostToolUse"
                    | "PostToolUseFailure"
                    | "SessionEnd"
                    | "PreCompact"
                    | "PostCompact"
                    | "Notification"
                    | "PermissionRequest"
            )
        {
            return true;
        }
        let Some(groups) = groups.as_array_mut() else {
            return true;
        };
        let original = groups.len();
        groups.retain_mut(|group| {
            if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = list.len();
                list.retain(|hook| !retired(hook, names));
                changed |= before != list.len();
                return before == 0 || !list.is_empty();
            }
            !retired(group, names)
        });
        changed |= groups.len() != original;
        original == 0 || !groups.is_empty()
    });
    changed
}

pub(crate) fn scan(root: &Path) -> Result<Inventory> {
    let mut inventory = Inventory::default();
    if safe_path(root, ".trellis")?.is_dir() {
        inventory.add("trellis", "conflict", ".trellis");
    }
    let marker = regex::Regex::new(r"(?i-u)<!--\s*TRELLIS\s*:")?;
    for file in ["AGENTS.md", "CLAUDE.md"] {
        let path = safe_path(root, file)?;
        if path.is_file() && marker.is_match(&fs::read_to_string(path)?) {
            inventory.add("trellis", "conflict", file);
        }
    }
    for dir in [
        ".claude/agents",
        ".cursor/agents",
        ".cursor/commands",
        ".agents/skills",
        ".codex/agents",
    ] {
        let path = safe_path(root, dir)?;
        if !path.is_dir() {
            continue;
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let prefix = if dir.ends_with("commands") {
                "trellis"
            } else {
                "trellis-"
            };
            if !name.to_ascii_lowercase().starts_with(prefix) {
                continue;
            }
            let file = format!("{dir}/{name}");
            let path = safe_path(root, &file)?;
            if path.is_dir() || (dir != ".agents/skills" && path.is_file()) {
                inventory.add("trellis", "conflict", &file);
            }
        }
    }
    let mut hooks = Vec::new();
    for dir in HOOKS {
        for file in files(root, dir, usize::MAX)? {
            let bytes = fs::read(safe_path(root, &file)?)?;
            if file.to_ascii_lowercase().contains("trellis")
                || bytes
                    .windows(7)
                    .any(|window| window.eq_ignore_ascii_case(b"trellis"))
            {
                inventory.add("trellis", "conflict", &file);
                hooks.push(file);
            }
        }
    }
    for file in Host::ALL.map(Host::file) {
        if hook::user_settings(root, file)? {
            continue;
        }
        let path = safe_path(root, file)?;
        if !path.is_file() {
            continue;
        }
        let raw = fs::read_to_string(path)?;
        let names = references(root, file, &hooks)?;
        match hook::strict::decode(raw.as_bytes()) {
            Ok(mut data) => {
                if clean_settings(&mut data, file, &names) {
                    inventory.add("trellis", "conflict", file);
                } else if names.raw_matches(&raw) {
                    inventory.add("trellis", "rule-source", file);
                }
            }
            Err(_) if names.raw_matches(&raw) => inventory.add("trellis", "conflict", file),
            Err(_) => (),
        }
    }
    if safe_path(root, ".cursorrules")?.is_file() {
        inventory.add("cursor", "conflict", ".cursorrules");
    }
    for file in files(root, ".cursor/rules", 1)?
        .into_iter()
        .filter(|s| s.ends_with(".mdc"))
    {
        let globs = globs(&fs::read_to_string(safe_path(root, &file)?)?);
        inventory.items.push(Item {
            framework: "cursor",
            category: "rule-source",
            path: file,
            globs,
        });
    }
    for (framework, file) in [
        ("claude", "CLAUDE.md"),
        ("copilot", ".github/copilot-instructions.md"),
        ("windsurf", ".windsurfrules"),
    ] {
        if safe_path(root, file)?.is_file() {
            inventory.add(framework, "rule-source", file);
        }
    }
    for (framework, dir) in [
        ("trellis", ".trellis/spec"),
        ("windsurf", ".windsurf/rules"),
        ("spec-kit", ".specify"),
        ("bmad", "_bmad"),
    ] {
        if safe_path(root, dir)?.is_dir() {
            inventory.add(framework, "rule-source", dir);
            for file in files(root, dir, usize::MAX)? {
                if framework == "windsurf" || file.ends_with(".md") || file.ends_with(".mdc") {
                    inventory.add(framework, "rule-source", &file);
                }
            }
        }
    }
    for (framework, dir) in [
        ("project", "docs/adr"),
        ("trellis", ".trellis/tasks/archive"),
    ] {
        if safe_path(root, dir)?.is_dir() {
            inventory.add(framework, "memory-source", dir);
        }
    }
    for file in [
        "package.json",
        "Cargo.toml",
        "go.mod",
        "pyproject.toml",
        "Makefile",
    ]
    .map(str::to_owned)
    .into_iter()
    .chain(
        files(root, ".github/workflows", 1)?
            .into_iter()
            .filter(|f| f.ends_with(".yml") || f.ends_with(".yaml")),
    ) {
        if safe_path(root, &file)?.is_file() {
            inventory.add("project", "gate-source", &file);
        }
    }
    inventory
        .items
        .sort_by(|left, right| left.path.cmp(&right.path));
    Ok(inventory)
}

pub(crate) fn plan(root: &Path) -> Result<Value> {
    let items = scan(root)?.items;
    Ok(
        json!({"conflicts":items.iter().filter(|item|item.category=="conflict").collect::<Vec<_>>(),"suggestedGates":init::detect(root)?,"suggestedMemorySources":items.iter().filter(|item|item.category=="memory-source").map(|item|&item.path).collect::<Vec<_>>(),"ruleSources":items.iter().filter(|item|(item.category=="rule-source"||item.path==".cursorrules") && root.join(&item.path).is_file()).collect::<Vec<_>>()}),
    )
}

pub(crate) fn cleanup(root: &Path, state: Option<&Path>, dry_run: bool) -> Result<Value> {
    let conflicts: Vec<_> = scan(root)?
        .items
        .into_iter()
        .filter(|item| item.category == "conflict")
        .collect();
    let hooks: Vec<_> = conflicts
        .iter()
        .filter(|item| {
            HOOKS.iter().any(|dir| {
                item.path
                    .strip_prefix(dir)
                    .is_some_and(|suffix| suffix.starts_with('/'))
            })
        })
        .map(|item| item.path.clone())
        .collect();
    let mut plan = Plan::default();
    for item in conflicts {
        let file = item.path.as_str();
        let path = safe_path(root, file)?;
        if path.is_dir() {
            plan.tree(root, file)?;
        } else if matches!(file, "AGENTS.md" | "CLAUDE.md") {
            let text = fs::read_to_string(path)?;
            if let Some(body) = init::strip(&text, "TRELLIS", file)? {
                plan.edit(
                    file,
                    text.as_bytes(),
                    (!body.is_empty()).then(|| body.into_bytes()),
                );
            }
        } else if Host::ALL.iter().any(|host| host.file() == file) {
            let bytes = fs::read(path)?;
            let mut data = hook::strict::decode(&bytes)
                .with_context(|| format!("Cannot safely edit {file}"))?;
            ensure!(
                clean_settings(&mut data, file, &references(root, file, &hooks)?),
                "Cannot safely isolate Trellis hooks in {file}"
            );
            let replacement = if data.as_object().is_some_and(|s| s.is_empty()) {
                None
            } else {
                Some(format!("{}\n", serde_json::to_string_pretty(&data)?).into_bytes())
            };
            plan.edit(file, &bytes, replacement);
        } else {
            plan.remove(file);
        }
    }
    snapshot::apply(root, Operation::Migrate, plan, state, dry_run)
}

use crate::config;
#[path = "mem_alias.rs"]
mod aliases;
use crate::paths::{ascii_slug, display, js_whitespace, relative, resolve, trim};
use anyhow::{Result, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{
    Deserialize, Serialize,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, json, value::RawValue};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashSet;
use std::env;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};
use walkdir::WalkDir;

pub(crate) const SOURCES: [&str; 7] = [
    "keel",
    "claude",
    "codex",
    "opencode",
    "antigravity",
    "gemini",
    "custom",
];
const ACTIVE_SESSION_VARS: [&str; 3] = [
    "KEEL_MEM_EXCLUDE_SESSION",
    "CLAUDE_SESSION_ID",
    "CODEX_THREAD_ID",
];

struct Document {
    source: &'static str,
    path: PathBuf,
    root: Option<PathBuf>,
    modified_ms: i64,
    claude_dir: Option<String>,
}

impl Document {
    fn id(&self) -> String {
        let native = self.path.to_string_lossy();
        #[cfg(windows)]
        let native = native.replace('/', "\\");
        let digest = Sha256::digest(native.as_bytes());
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let base = ascii_slug(&stem, "_-");
        let base = if base.is_empty() {
            "doc"
        } else {
            &base[..base.len().min(24)]
        };
        format!(
            "{}:{base}-{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.source, digest[0], digest[1], digest[2], digest[3], digest[4]
        )
    }

    fn file(&self, root: &Path) -> String {
        if self.source == "keel" {
            relative(root, &self.path)
        } else {
            display(&self.path)
        }
    }
}

fn validate_source(source: Option<&str>) -> Result<()> {
    if let Some(source) = source.filter(|source| !source.is_empty())
        && !SOURCES.contains(&source)
    {
        bail!(
            "Invalid memory source {source:?}: expected {}. Tasks and rules use `keel`.",
            SOURCES.join(", ")
        );
    }
    Ok(())
}

fn locations(root: &Path, source: Option<&str>) -> Result<Vec<(&'static str, PathBuf)>> {
    locations_scoped(root, source, true)
}

fn locations_scoped(
    root: &Path,
    source: Option<&str>,
    include_custom_env: bool,
) -> Result<Vec<(&'static str, PathBuf)>> {
    let config = config::load(root)?;
    let selected = |name: &str| source.is_none_or(|filter| filter.is_empty() || filter == name);
    let mut dirs = Vec::new();
    if selected("keel") {
        dirs.extend([
            ("keel", root.join(".keel/tasks")),
            ("keel", root.join(".keel/rules")),
        ]);
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(env::home_dir);
    if let Some(home) = home {
        for (name, directory) in [
            ("claude", ".claude/projects"),
            ("codex", ".codex/sessions"),
            ("opencode", ".local/share/opencode"),
            ("antigravity", ".gemini/antigravity/brain"),
            ("gemini", ".gemini/tmp"),
        ] {
            if selected(name) {
                dirs.push((name, resolve(&home, Path::new(directory))?));
            }
        }
    }
    if selected("custom") {
        let mut seen = HashSet::new();
        let mut add = |path| {
            if seen.insert(PathBuf::clone(&path)) {
                dirs.push(("custom", path));
            }
        };
        for source in config.sources {
            add(resolve(root, Path::new(&source))?);
        }
        if include_custom_env && let Some(value) = env::var_os("KEEL_MEM_DIRS") {
            for dir in env::split_paths(&value) {
                let text = dir.to_string_lossy();
                let text = trim(&text);
                if !text.is_empty() {
                    add(resolve(Path::new("."), Path::new(text))?);
                }
            }
        }
    }

    Ok(dirs)
}

fn source_documents(source: &'static str, dir: PathBuf) -> impl Iterator<Item = Document> {
    WalkDir::new(&dir)
        .min_depth(1)
        .max_depth(match source {
            "gemini" => 3,
            "antigravity" => 4,
            _ => usize::MAX,
        })
        .sort_by_file_name()
        .into_iter()
        .filter_entry(move |entry| match (source, entry.depth()) {
            ("gemini", 2) => entry.file_name() == "chats",
            ("gemini", 3) | ("antigravity", 4) => entry.file_type().is_file(),
            ("antigravity", 2) => entry.file_name() == ".system_generated",
            ("antigravity", 3) => entry.file_name() == "logs",
            _ => true,
        })
        .filter_map(Result::ok)
        .filter_map(move |entry| {
            if !entry.file_type().is_file() {
                return None;
            }
            let ext = entry.path().extension().and_then(|ext| ext.to_str());
            let relative = entry.path().strip_prefix(&dir).unwrap();
            let mut parts = relative.iter();
            let first = parts.next();
            let special = match source {
                "antigravity" => {
                    parts.as_path() == Path::new(".system_generated/logs/transcript.jsonl")
                }
                "gemini" => {
                    parts.next().is_some_and(|part| part == "chats")
                        && parts.count() == 1
                        && ext == Some("json")
                }
                _ => false,
            };
            if !special
                && !matches!(
                    (source, ext),
                    ("keel" | "custom", Some("md"))
                        | ("custom" | "claude" | "codex" | "opencode", Some("jsonl"))
                )
            {
                return None;
            }
            let time = entry
                .metadata()
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            let rounded = time.checked_add(Duration::from_micros(500)).unwrap_or(time);
            let claude_dir = first
                .filter(|_| source == "claude")
                .map(|part| part.to_string_lossy().to_lowercase());
            Some(Document {
                source,
                claude_dir,
                path: entry.into_path(),
                root: None,
                modified_ms: DateTime::<Utc>::from(rounded).timestamp_millis(),
            })
        })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Source {
    source: &'static str,
    session_count: usize,
    locations: Vec<String>,
}

pub(crate) fn sources(root: &Path, source: Option<&str>) -> Result<Vec<Source>> {
    validate_source(source)?;
    let mut stats: Vec<Source> = Vec::new();
    for (name, dir) in locations(root, source)? {
        if stats.last().is_none_or(|stats| stats.source != name) {
            stats.push(Source {
                source: name,
                session_count: 0,
                locations: Vec::new(),
            });
        }
        if dir.is_dir()
            && let Some(stats) = stats.last_mut()
        {
            stats.locations.push(display(&dir));
            stats.session_count += source_documents(name, dir)
                .filter(|doc| {
                    detail(
                        root,
                        doc,
                        &AttributionRoots::default(),
                        &mut aliases::Cache::new(),
                        false,
                        0..0,
                        false,
                    )
                    .is_some()
                })
                .count();
        }
    }
    Ok(stats)
}

#[derive(Deserialize, Default)]
struct Frame<'line> {
    #[serde(borrow)]
    message: Option<&'line RawValue>,
    #[serde(borrow)]
    payload: Option<&'line RawValue>,
    #[serde(borrow, rename = "type")]
    kind: Option<&'line RawValue>,
    #[serde(borrow)]
    role: Option<&'line RawValue>,
    #[serde(borrow)]
    content: Option<&'line RawValue>,
    #[serde(borrow)]
    text: Option<&'line RawValue>,
    #[serde(borrow)]
    timestamp: Option<&'line RawValue>,
    #[serde(borrow)]
    created_at: Option<&'line RawValue>,
}

fn string(raw: Option<&RawValue>) -> Option<Cow<'_, str>> {
    let raw = raw?.get();
    let unquoted = raw.strip_prefix('"')?.strip_suffix('"')?;
    if unquoted.contains('\\') {
        serde_json::from_str(raw).ok().map(Cow::Owned)
    } else {
        Some(Cow::Borrowed(unquoted))
    }
}

fn content(raw: &RawValue) -> Option<String> {
    if let Some(text) = string(Some(raw)) {
        let text = trim(&text);
        return (!text.is_empty()).then(|| text.to_owned());
    }
    if !raw.get().starts_with('[') {
        return None;
    }
    let blocks: Vec<Value> = serde_json::from_str(raw.get()).ok()?;
    let text = blocks
        .iter()
        .filter_map(|block| {
            block
                .as_str()
                .or_else(|| block["text"].as_str())
                .or_else(|| block["content"].as_str())
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = trim(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

fn json_turn(source: &str, line: &str, visit: &mut impl FnMut(&'static str, &str, Option<&str>)) {
    if !line.starts_with('{') {
        return;
    }
    let Ok(outer) = serde_json::from_str::<Frame>(line) else {
        return;
    };
    if source == "antigravity" {
        let role = match string(outer.kind).as_deref() {
            Some("USER_INPUT") => "user",
            Some("PLANNER_RESPONSE") => "assistant",
            _ => return,
        };
        if let Some(text) = outer.content.and_then(content) {
            let stamp = string(outer.created_at);
            visit(
                role,
                &text,
                stamp.as_deref().filter(|text| !text.is_empty()),
            );
        }
        return;
    }
    let nested = [outer.message, outer.payload]
        .into_iter()
        .flatten()
        .find(|raw| raw.get().starts_with(['{', '[']))
        .map(|raw| serde_json::from_str::<Frame>(raw.get()).unwrap_or_default());
    let message = nested.as_ref().unwrap_or(&outer);
    let role = match string(message.role)
        .or_else(|| string(outer.kind))
        .as_deref()
    {
        Some("user" | "human") => "user",
        Some("assistant" | "model") => "assistant",
        _ => return,
    };
    if let Some(text) = [message.content, message.text, outer.content, outer.text]
        .into_iter()
        .flatten()
        .find_map(content)
    {
        let timestamp = string(outer.timestamp).or_else(|| string(outer.created_at));
        visit(
            role,
            &text,
            timestamp.as_deref().filter(|stamp| !stamp.is_empty()),
        );
    }
}

fn decode_raw_path(value: &str) -> Option<Cow<'_, str>> {
    if value
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("file://"))
    {
        let url = url::Url::parse(value).ok()?;
        let path = percent_encoding::percent_decode_str(url.path())
            .decode_utf8()
            .ok()?;
        let path = if matches!(path.as_bytes(), [b'/',letter,b':',b'/',..] if letter.is_ascii_alphabetic())
        {
            &path[1..]
        } else {
            &path
        };
        let decoded = url
            .host_str()
            .map_or_else(|| path.to_owned(), |host| format!("//{host}{path}"));
        Some(Cow::Owned(decoded))
    } else {
        Some(Cow::Borrowed(value))
    }
}

fn normalized_path(value: &str) -> Option<String> {
    let decoded = decode_raw_path(value)?;
    let separators = decoded.replace('\\', "/");
    let value = if let Some(rest) = separators.strip_prefix("//?/") {
        if rest
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("unc/"))
        {
            format!("//{}", &rest[4..])
        } else {
            rest.to_owned()
        }
    } else {
        separators
    };
    let windows = value.starts_with("//")
        || matches!(value.as_bytes(), [letter,b':',b'/',..] if letter.is_ascii_alphabetic());
    let value = if windows { value.to_lowercase() } else { value };
    let (prefix, rest, anchor) = if let Some(rest) = value.strip_prefix("//") {
        ("//", rest, 2)
    } else if let Some(rest) = value.strip_prefix('/') {
        ("/", rest, 0)
    } else if windows {
        (&value[..2], &value[3..], 0)
    } else {
        return None;
    };
    let mut parts = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > anchor => {
                parts.pop();
            }
            ".." => {}
            part => parts.push(part),
        }
    }
    if parts.len() < anchor {
        return None;
    }
    let relative = parts.join("/");
    Some(if prefix.ends_with('/') || relative.is_empty() {
        format!("{prefix}{relative}")
    } else {
        format!("{prefix}/{relative}")
    })
}

fn canonical_normalized_path(path: &Path) -> Option<String> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        let text = canon.to_string_lossy();
        #[cfg(windows)]
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return normalized_path(&format!("//{unc}"));
        }
        #[cfg(windows)]
        if let Some(local) = text.strip_prefix(r"\\?\") {
            return normalized_path(local);
        }
        return normalized_path(&text);
    }
    normalized_path(&path.to_string_lossy())
}

fn path_matches_root(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|suffix| root.ends_with('/') || suffix.starts_with('/'))
}

const METADATA_KEYS: &[&str] = &[
    "cwd",
    "workspace",
    "workspacePath",
    "workspaceRoot",
    "workspaceUri",
    "workspaceFolders",
    "workspaces",
    "projectPath",
];

fn ignored_record(value: &Value) -> bool {
    ["type", "role", "event"].into_iter().filter_map(|key| value[key].as_str()).any(|key| {
        let key = key.to_ascii_lowercase();
        matches!(key.as_str(), "tool" | "function" | "tool_result" | "toolresult" | "tool_output" |
            "function_call_output" | "custom_tool_call_output" | "functionresponse" | "function_response" |
            "tool_response" | "toolresponse" | "search_result" | "search_results")
            // OpenCode's tool part is a call envelope, not the chat's role=tool output.
            && !(key == "tool" && value["type"] == "tool" && value["role"].is_null() && !value["state"]["input"].is_null())
    })
}

fn maybe_attribution(line: &str) -> bool {
    static MARKER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i-u)"(?:cwd|workspace(?:s|path|root|uri|folders)?|projectpath|tool_calls|toolcalls|functioncall|function_call|arguments|parameters|params|input|command(?:[_-]*line)?|cmd(?:[_-]*line)?|script|argv|work[_-]*dir|working[_-]*directory|directory|file[_-]*path|target[_-]*file|absolute[_-]*path|search[_-]*path|paths|fs[_-]*path|root|path|uri)"[ \t]*:"#).unwrap()
    });
    MARKER.is_match(line)
}

fn memory_call(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('-', "_");
    name.ends_with("keel_mem_search")
}

fn memory_command(command: &str) -> bool {
    static MEMORY: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
        regex::bytes::Regex::new(r#"(?i-u)\b(?:keel(?:\.exe)?["']?[ \t]+(?:[^\r\n;&|]*[ \t]+)?mem[ \t]+search|keel_mem_search)\b"#).unwrap()
    });
    MEMORY.is_match(command.as_bytes())
}

fn command_paths(command: &str, mut path: impl FnMut(&str)) {
    if memory_command(command) {
        return;
    }
    static ARGV: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?:"([^"\r\n]*)"|'([^'\r\n]*)'|([^ \t\r\n"';&|]+))"#).unwrap()
    });
    for item in ARGV.captures_iter(command) {
        let part = item
            .get(1)
            .or_else(|| item.get(2))
            .or_else(|| item.get(3))
            .unwrap()
            .as_str();
        let candidate = if let Some((key, value)) = part.split_once('=') {
            if !matches!(
                key,
                "--root" | "--cwd" | "--workdir" | "--directory" | "--path" | "--file" | "--repo"
            ) {
                continue;
            }
            value
        } else {
            part
        };
        path(candidate);
    }
}

fn is_command_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().replace(['_', '-'], "").as_str(),
        "command" | "cmd" | "script" | "argv" | "commandline" | "cmdline"
    )
}

fn keyed_paths(value: &Value, mut path: impl FnMut(&str)) {
    fn path_values(value: &Value, path: &mut impl FnMut(&str)) {
        match value {
            Value::String(text) => path(text),
            Value::Array(items) => items.iter().for_each(|item| path_values(item, path)),
            Value::Object(fields) => {
                for (key, value) in fields {
                    if is_path_key(key) {
                        path_values(value, path);
                    }
                }
            }
            _ => {}
        }
    }
    fn is_path_key(key: &str) -> bool {
        matches!(
            key.to_ascii_lowercase().replace(['_', '-'], "").as_str(),
            "root"
                | "cwd"
                | "workdir"
                | "workingdirectory"
                | "directory"
                | "path"
                | "paths"
                | "filepath"
                | "targetfile"
                | "absolutepath"
                | "searchpath"
                | "uri"
                | "fspath"
                | "workspace"
                | "workspaces"
                | "workspacepath"
                | "workspaceroot"
                | "workspaceuri"
                | "workspacefolders"
                | "projectpath"
        )
    }
    fn contains_memory_command(value: &Value) -> bool {
        value.as_object().is_some_and(|fields| {
            fields.iter().any(|(key, command)| {
                is_command_key(key)
                    && (command.as_str().is_some_and(memory_command)
                        || command.as_array().is_some_and(|parts| {
                            memory_command(
                                &parts
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            )
                        }))
            })
        })
    }
    fn input_fields(value: &Value, path: &mut impl FnMut(&str)) {
        if ignored_record(value) || contains_memory_command(value) {
            return;
        }
        if let Some(fields) = value.as_object() {
            for (key, value) in fields {
                let key = key.to_ascii_lowercase();
                if is_path_key(&key) {
                    path_values(value, path);
                } else if is_command_key(&key) {
                    if let Some(command) = value.as_str() {
                        command_paths(command, &mut *path);
                    } else if let Some(args) = value.as_array() {
                        let strings: Vec<_> = args.iter().filter_map(Value::as_str).collect();
                        let command = strings.join(" ");
                        if !strings.iter().any(|part| memory_call(part))
                            && !memory_command(&command)
                        {
                            for arg in strings {
                                let arg = arg.split_once('=').map_or(arg, |(_, value)| value);
                                path(arg);
                            }
                        }
                    }
                } else if matches!(
                    key.as_str(),
                    "options"
                        | "params"
                        | "parameters"
                        | "input"
                        | "args"
                        | "arguments"
                        | "files"
                        | "targets"
                ) {
                    input_fields(value, path);
                }
            }
        } else if let Some(items) = value.as_array() {
            for item in items {
                input_fields(item, path);
            }
        } else if let Some(text) = value.as_str()
            && matches!(trim(text).chars().next(), Some('{' | '['))
            && let Ok(parsed) = serde_json::from_str::<Value>(text)
        {
            input_fields(&parsed, path);
        }
    }
    fn calls(value: &Value, trusted_call: bool, path: &mut impl FnMut(&str)) {
        if ignored_record(value) {
            return;
        }
        if let Some(items) = value.as_array() {
            for item in items {
                calls(item, trusted_call, path);
            }
            return;
        }
        if !value.is_object() {
            return;
        }
        let kind = value["type"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_call = trusted_call
            || matches!(
                kind.as_str(),
                "tool_use"
                    | "tool_call"
                    | "toolcall"
                    | "function_call"
                    | "functioncall"
                    | "custom_tool_call"
                    | "tool_invocation"
                    | "tool"
            );
        if is_call {
            let name = ["name", "tool", "toolName", "tool_name", "functionName"]
                .into_iter()
                .find_map(|key| value[key].as_str())
                .or(value["function"]["name"].as_str());
            if name.is_some_and(memory_call) || contains_memory_command(value) {
                return;
            }
            input_fields(value, path);
            input_fields(&value["state"]["input"], path);
            if value["content"].is_object() || value["content"].is_array() {
                calls(&value["content"], true, path);
            }
            if value["function"].is_object() {
                calls(&value["function"], true, path);
            }
        }
        for key in [
            "tool_calls",
            "toolCalls",
            "functionCall",
            "function_call",
            "toolCall",
            "tool_call",
            "toolUse",
        ] {
            calls(&value[key], true, path);
        }
        for key in [
            "message",
            "payload",
            "parts",
            "content",
            "steps",
            "contentBlocks",
            "toolInvocations",
        ] {
            calls(&value[key], false, path);
        }
    }
    if ignored_record(value) {
        return;
    }
    for record in [
        value,
        &value["payload"],
        &value["metadata"],
        &value["message"],
        &value["payload"]["metadata"],
    ] {
        if !ignored_record(record) {
            for key in METADATA_KEYS {
                path_values(&record[*key], &mut path);
            }
        }
    }
    calls(value, false, &mut path);
}

fn claude_project(root: &str, name: &str) -> bool {
    let encoded: String = root
        .encode_utf16()
        .map(|unit| {
            char::from_u32(u32::from(unit))
                .filter(char::is_ascii_alphanumeric)
                .unwrap_or('-')
        })
        .collect();
    name == encoded
        || (root.as_bytes().get(1) == Some(&b':')
            && name == format!("{}{}", &encoded[..1], &encoded[2..]))
}

struct RootNeedle {
    path: String,
    leaf: Option<regex::bytes::Regex>,
}

fn name_needle(name: &str) -> regex::bytes::Regex {
    // Regex's byte-mode ASCII fold avoids lowercasing/allocating a copy of
    // every transcript line. Include both whole and standard URI encodings.
    let raw = name
        .chars()
        .map(|ch| {
            if ch.is_ascii() {
                regex::escape(&ch.to_string())
            } else {
                ch.encode_utf8(&mut [0; 4])
                    .bytes()
                    .map(|b| format!(r"\x{b:02x}"))
                    .collect::<String>()
            }
        })
        .collect();
    let mut choices = vec![raw];
    if !name.is_ascii() || name.contains([' ', '%', '#', '?', '"', '\\']) {
        use percent_encoding::{CONTROLS, utf8_percent_encode};
        const URI: &percent_encoding::AsciiSet = &CONTROLS
            .add(b' ')
            .add(b'%')
            .add(b'#')
            .add(b'?')
            .add(b'"')
            .add(b'\\');
        choices.push(regex::escape(&utf8_percent_encode(name, URI).to_string()));
    }
    if !name.is_ascii() {
        // Alternative JSON serializers may escape Unicode scalars; defer to
        // decoded structure (and Windows's Unicode case folding) in that case.
        choices.push(r"\\u[0-9a-f]{4}|[\x80-\xFF]".to_owned());
    }
    regex::bytes::Regex::new(&format!("(?i-u:{})", choices.join("|"))).unwrap()
}

#[derive(Default)]
struct AttributionRoots {
    targets: Vec<RootNeedle>,
    neighborhoods: Vec<String>,
    aliases: Vec<regex::bytes::Regex>,
    lock: Option<String>,
}

impl AttributionRoots {
    fn new(paths: Vec<String>, lock: Option<String>) -> Self {
        let mut result = Self {
            lock,
            ..Self::default()
        };
        let mut inspected = HashSet::new();
        for path in paths {
            let last = leaf(&path);
            // A sibling symlink can spell the whole project name differently.
            // Discover alias spellings only beside trusted selected roots; the
            // capped inventory does not inspect any transcript-supplied path.
            if let Some(parent) = path.rsplit_once('/').map(|(parent, _)| parent)
                && !parent.starts_with("//")
                && !parent.is_empty()
                && !parent.ends_with(':')
            {
                if !result.neighborhoods.iter().any(|item| item == parent) {
                    result.neighborhoods.push(parent.to_owned());
                }
                if let Some((base, _)) = parent.rsplit_once('/')
                    && !base.is_empty()
                    && !base.ends_with(':')
                    && !result.neighborhoods.iter().any(|item| item == base)
                {
                    result.neighborhoods.push(base.to_owned());
                }
                if Path::new(parent).is_absolute()
                    && inspected.insert(parent.to_owned())
                    && let Ok(entries) = std::fs::read_dir(parent)
                {
                    for entry in entries.take(256).filter_map(std::result::Result::ok) {
                        if entry.file_type().is_ok_and(|kind| kind.is_symlink())
                            && let Ok(name) = entry.file_name().into_string()
                        {
                            result.aliases.push(name_needle(&name));
                        }
                    }
                }
            }
            let needle = last.map(name_needle);
            result.targets.push(RootNeedle { leaf: needle, path });
        }
        result
    }

    fn in_fallback_scope(&self, path: &str) -> bool {
        if let Some(locked) = &self.lock {
            return path_matches_root(path, locked);
        }
        if self
            .neighborhoods
            .iter()
            .any(|base| path_matches_root(path, base))
        {
            return true;
        }
        // A DOS short form may occur in a parent of the workspace too.
        // Try only the same drive as a trusted root, then the alias resolver
        // additionally requires a local volume (never UNC or a remote drive).
        cfg!(windows)
            && path.contains('~')
            && self.targets.iter().any(|target| {
                let bytes = path.as_bytes();
                bytes.get(1) == Some(&b':') && target.path.as_bytes().get(..2) == bytes.get(..2)
            })
    }
}

fn leaf(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    (!name.is_empty() && name != path).then_some(name)
}

struct Attribution<'a> {
    roots: &'a AttributionRoots,
    matched: Vec<bool>,
    remaining: usize,
}
impl<'a> Attribution<'a> {
    fn new(roots: &'a AttributionRoots, doc: &Document) -> Self {
        let matched: Vec<_> = roots
            .targets
            .iter()
            .map(|root| {
                doc.claude_dir
                    .as_ref()
                    .is_some_and(|name| claude_project(&root.path, name))
            })
            .collect();
        let remaining = matched.iter().filter(|&&owner| !owner).count();
        Self {
            roots,
            matched,
            remaining,
        }
    }

    fn mark(&mut self, path: &str) -> bool {
        let mut found = false;
        for (owned, root) in self.matched.iter_mut().zip(&self.roots.targets) {
            if !*owned && path_matches_root(path, &root.path) {
                *owned = true;
                self.remaining -= 1;
                found = true;
            }
        }
        found
    }

    fn observe(&mut self, record: &Value, cache: &mut aliases::Cache) {
        keyed_paths(record, |raw| {
            if self.remaining == 0 {
                return;
            }
            if let Some(path) = normalized_path(raw)
                && !self.mark(&path)
                && raw.len() <= 4096
                && self.roots.in_fallback_scope(&path)
            {
                if !cache.contains_key(raw) && cache.len() < 4096 {
                    let allowed = |p: &Path| {
                        normalized_path(&p.to_string_lossy()).is_some_and(|path| {
                            self.roots.in_fallback_scope(&path)
                                || self
                                    .roots
                                    .targets
                                    .iter()
                                    .any(|root| path_matches_root(&path, &root.path))
                        })
                    };
                    cache.insert(raw.to_owned(), aliases::resolve(raw, allowed));
                }
                if let Some(Some(canonical)) = cache.get(raw) {
                    self.mark(canonical);
                }
            }
        });
    }

    fn might_match(&self, line: &str) -> bool {
        let bytes = line.as_bytes();
        self.matched.iter().zip(&self.roots.targets).any(|(matched, root)| {
            !matched && root.leaf.as_ref().is_none_or(|needle| needle.is_match(bytes))
        }) || self.roots.aliases.iter().any(|needle| needle.is_match(bytes))
            || (cfg!(windows) && bytes.contains(&b'~'))
            // Percent encoding can represent only part of a basename or
            // encode ordinary ASCII too. Decode URI candidates before deciding.
            || (bytes.contains(&b'%') && file_uri_marker().is_match(bytes))
    }

    fn observe_line(&mut self, line: &str, cache: &mut aliases::Cache) {
        if self.remaining != 0
            && self.might_match(line)
            && maybe_attribution(line)
            && let Ok(record) = serde_json::from_str::<Value>(line)
        {
            self.observe(&record, cache);
        }
    }

    fn any(&self) -> bool {
        self.remaining < self.roots.targets.len()
    }
}

fn file_uri_marker() -> &'static regex::bytes::Regex {
    static FILE_URI: LazyLock<regex::bytes::Regex> =
        LazyLock::new(|| regex::bytes::Regex::new("(?i-u:file:)").unwrap());
    &FILE_URI
}

#[cfg(test)]
fn ownership(data: &Value, root: &str) -> Option<bool> {
    let mut result = None;
    keyed_paths(data, |text| {
        if let Some(path) = normalized_path(text) {
            result = Some(result.unwrap_or(false) || path_matches_root(&path, root));
        }
    });
    result
}

fn gemini_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return trim(text).to_owned();
    }
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| {
            part.as_str()
                .or_else(|| part["text"].as_str())
                .or_else(|| part["content"].as_str())
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches(js_whitespace)
        .to_owned()
}

struct Messages<'a, F>(&'a mut F);

impl<'de, F: FnMut(&Value)> DeserializeSeed<'de> for Messages<'_, F> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, F: FnMut(&Value)> Visitor<'de> for Messages<'_, F> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a messages array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(msg) = seq.next_element::<Value>()? {
            (self.0)(&msg);
        }
        Ok(())
    }
}

struct Chat<F> {
    message: F,
}

impl<'de, F: FnMut(&Value)> Visitor<'de> for Chat<F> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a Gemini chat object")
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut record = Value::Object(Default::default());
        let mut found = false;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "messages" if found => return Err(de::Error::duplicate_field("messages")),
                "messages" => {
                    map.next_value_seed(Messages(&mut self.message))?;
                    found = true;
                }
                _ if METADATA_KEYS.contains(&key.as_str())
                    || matches!(key.as_str(), "payload" | "metadata") =>
                {
                    record[&key] = map.next_value()?
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        if !found {
            return Err(de::Error::missing_field("messages"));
        }
        (self.message)(&record);
        Ok(())
    }
}

fn gemini_pass(reader: &mut impl BufRead, message: impl FnMut(&Value)) -> serde_json::Result<()> {
    let mut parser = serde_json::Deserializer::from_reader(reader);
    de::Deserializer::deserialize_map(&mut parser, Chat { message })?;
    parser.end()
}

fn text_chunks(reader: &mut impl Read, mut accept: impl FnMut(&str)) -> io::Result<()> {
    let mut buf = [0; 16 * 1024];
    let mut pending = 0;
    loop {
        let read = reader.read(&mut buf[pending..])?;
        if read == 0 {
            return if pending == 0 {
                Ok(())
            } else {
                Err(io::ErrorKind::InvalidData.into())
            };
        }
        let end = pending + read;
        let valid = match std::str::from_utf8(&buf[..end]) {
            Ok(text) => {
                accept(text);
                end
            }
            Err(err) if err.error_len().is_none() => {
                let valid = err.valid_up_to();
                accept(std::str::from_utf8(&buf[..valid]).map_err(io::Error::other)?);
                valid
            }
            Err(_) => return Err(io::ErrorKind::InvalidData.into()),
        };
        buf.copy_within(valid..end, 0);
        pending = end - valid;
    }
}

fn artifact_preview(file: &mut File, full: bool) -> io::Result<Option<String>> {
    let mut text = String::new();
    let mut prefix = String::new();
    let mut title_found = false;
    let mut nonempty = false;
    text_chunks(file, |chunk| {
        if full {
            text.push_str(chunk);
            return;
        }
        for ch in chunk.chars() {
            nonempty |= !js_whitespace(ch);
            if title_found {
                continue;
            }
            if ch == '\n' {
                let line = trim(&prefix);
                if !line.is_empty() && line != "---" {
                    title_found = true;
                } else {
                    prefix.clear();
                }
            } else if prefix.len() < 512 && (!prefix.is_empty() || !js_whitespace(ch)) {
                prefix.push(ch);
            }
        }
    })?;
    if full {
        Ok((!trim(&text).is_empty()).then_some(text))
    } else {
        Ok(nonempty.then_some(prefix))
    }
}

fn read_document(
    doc: &Document,
    roots: &AttributionRoots,
    cache: &mut aliases::Cache,
    full_artifact: bool,
    mut visit: impl FnMut(&'static str, &str, Option<&str>),
) -> Option<bool> {
    let intrinsic = matches!(doc.source, "keel" | "custom");
    let mut file = File::open(&doc.path).ok()?;
    if doc.source == "keel" || doc.path.extension().is_some_and(|ext| ext == "md") {
        if let Ok(Some(text)) = artifact_preview(&mut file, full_artifact) {
            visit("artifact", trim(&text), None);
        }
        return Some(intrinsic);
    }
    let no_roots = AttributionRoots::default();
    let mut rate = Attribution::new(if intrinsic { &no_roots } else { roots }, doc);
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if doc.source == "gemini" {
        gemini_pass(&mut reader, |msg| {
            if rate.remaining != 0 {
                rate.observe(msg, cache);
            }
            let role = match msg["type"].as_str().or_else(|| msg["role"].as_str()) {
                Some("user") => "user",
                Some("gemini" | "model" | "assistant") => "assistant",
                _ => return,
            };
            let text = [
                &msg["content"]["parts"],
                &msg["content"],
                &msg["parts"],
                &msg["text"],
            ]
            .into_iter()
            .find(|value| !value.is_null())
            .map(gemini_text)
            .unwrap_or_default();
            if !text.is_empty() {
                visit(
                    role,
                    &text,
                    msg["timestamp"]
                        .as_str()
                        .or_else(|| msg["created_at"].as_str())
                        .filter(|s| !s.is_empty()),
                );
            }
        })
        .ok()?;
        return Some(rate.any());
    }

    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(text) = std::str::from_utf8(&line) {
                    let text = trim(text);
                    rate.observe_line(text, cache);
                    json_turn(doc.source, text, &mut visit);
                }
            }
        }
    }
    Some(intrinsic || rate.any())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Session {
    id: String,
    source: &'static str,
    file: String,
    title: String,
    updated_at: String,
    turn_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<String>,
}

fn selected_documents(
    root: &Path,
    linked: Option<&[PathBuf]>,
    source: Option<&str>,
    restricted: bool,
) -> Result<impl Iterator<Item = Document> + use<>> {
    let mut locations = Vec::new();
    let others = linked
        .into_iter()
        .flatten()
        .map(PathBuf::as_path)
        .filter(|target| *target != root);
    for target in std::iter::once(root).chain(others) {
        for (name, dir) in locations_scoped(target, source, linked.is_none() && !restricted)? {
            if restricted
                && matches!(name, "keel" | "custom")
                && !crate::paths::canonicalize(&dir).is_ok_and(|real| real.starts_with(target))
            {
                continue;
            }
            let owner = (linked.is_some() && matches!(name, "keel" | "custom"))
                .then(|| target.to_path_buf());
            locations.push((name, dir, owner));
        }
    }
    let mut seen = HashSet::new();
    locations.retain(|(name, dir, _)| seen.insert((*name, dir.clone())));
    Ok(locations.into_iter().flat_map(|(source, dir, owner)| {
        source_documents(source, dir).map(move |mut doc| {
            doc.root.clone_from(&owner);
            doc
        })
    }))
}

#[derive(Clone, Copy)]
pub(crate) struct MemoryScope<'a> {
    pub restricted: bool,
    pub include_worktrees: bool,
    pub locked_root: Option<&'a Path>,
}

impl Default for MemoryScope<'_> {
    fn default() -> Self {
        Self {
            restricted: false,
            include_worktrees: true,
            locked_root: None,
        }
    }
}

fn attribution_roots(
    root: &Path,
    linked: Option<&[PathBuf]>,
    source: Option<&str>,
    scope: MemoryScope<'_>,
) -> AttributionRoots {
    if matches!(source, Some("keel" | "custom")) {
        return AttributionRoots::default();
    }
    let lock = scope.locked_root.and_then(canonical_normalized_path);
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let mut enumerated = HashSet::new();
    let mut add = |root: String| {
        if seen.insert(root.clone()) {
            paths.push(root);
        }
    };
    for root in std::iter::once(root).chain(linked.into_iter().flatten().map(PathBuf::as_path)) {
        let Some(path) = canonical_normalized_path(root) else {
            continue;
        };
        add(path.clone());
        if !scope.include_worktrees || !enumerated.insert(path.clone()) {
            continue;
        }
        let group = crate::git::worktree_roots(root)
            .iter()
            .filter_map(|p| normalized_path(&p.to_string_lossy()))
            .collect::<Vec<_>>();
        let Some(owner) = group
            .iter()
            .filter(|top| path_matches_root(&path, top))
            .max_by_key(|top| top.len())
        else {
            continue;
        };
        // Keep a nested Keel project's relative directory inside each of
        // its worktrees rather than broadening to the whole repository.
        let suffix = &path[owner.len()..];
        for top in &group {
            let related = format!("{top}{suffix}");
            if lock
                .as_ref()
                .is_none_or(|fence| path_matches_root(&related, fence))
            {
                add(related);
            }
            if suffix.is_empty() {
                enumerated.insert(top.clone());
            }
        }
    }
    AttributionRoots::new(paths, lock)
}

fn title(text: &str, path: &Path) -> String {
    let Some(line) = text
        .lines()
        .map(trim)
        .find(|line| !line.is_empty() && *line != "---")
    else {
        return path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
    };
    let line = line
        .trim_start_matches('#')
        .trim_start_matches(js_whitespace);
    line.chars().take(80).collect()
}

#[derive(Serialize)]
struct Turn {
    role: &'static str,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Detail {
    summary: Session,
    turns: Vec<Turn>,
    #[serde(rename = "startTurn", skip_serializing_if = "Option::is_none")]
    start_turn: Option<usize>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct SyncCursor {
    pub last_synced_turn: usize,
    pub byte_offset: u64,
    pub modified_ms: i64,
}

fn sync_documents(root: &Path, keel_only: bool) -> Result<Vec<Document>> {
    let mut documents = if keel_only { Vec::new() } else {
        selected_documents(root, None, None, true)?.filter(|doc| doc.source != "keel").collect::<Vec<_>>()
    };
    let settings = crate::context_client::settings::load(root)?;
    let secret_files = crate::context_client::settings::secret_files(root);
    let mut ignores = ignore::gitignore::GitignoreBuilder::new(root);
    for pattern in settings.ignore { ignores.add_line(None, &pattern)?; }
    let ignores = ignores.build()?;
    for entry in WalkDir::new(root.join(".keel")).follow_links(false).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() { continue; }
        let path = entry.path();
        if keel_only && !path.starts_with(root.join(".keel/tasks")) && !path.starts_with(root.join(".keel/rules")) { continue; }
        if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("config.local.yaml") || name == ".env" || name.starts_with(".env.")) || ignores.matched_path_or_any_parents(path, false).is_ignore() { continue; }
        if path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("key") || extension.eq_ignore_ascii_case("pem")) { continue; }
        if crate::context_client::settings::no_links(path).is_err() { continue; }
        if crate::paths::canonicalize(path).is_ok_and(|path| secret_files.contains(&path)) { continue; }
        let Ok(metadata) = path.metadata() else { continue };
        if metadata.len() > 2 * 1024 * 1024 { continue; }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        if text.contains('\0') { continue; }
        documents.push(Document {
            source: "keel", path: path.to_owned(), root: None, claude_dir: None,
            modified_ms: DateTime::<Utc>::from(metadata.modified().unwrap_or(UNIX_EPOCH)).timestamp_millis(),
        });
    }
    Ok(documents)
}

pub(crate) fn sync_watch_dirs(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(locations_scoped(root, None, false)?.into_iter()
        .filter(|(source, directory)| !matches!(*source, "keel" | "custom") && directory.is_dir())
        .map(|(_, directory)| directory).collect())
}

fn sync_tail(doc: &Document, offset: u64, start: usize) -> Result<(Vec<Value>, usize, u64)> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(&doc.path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file);
    let mut bytes = offset;
    let mut turns = Vec::new();
    let mut count = start;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || !line.ends_with(b"\n") { break; }
        bytes += read as u64;
        if let Ok(text) = std::str::from_utf8(&line) {
            json_turn(doc.source, trim(text), &mut |role, text, timestamp| {
                count += 1;
                turns.push(json!({"turnNo":count,"role":role,"text":crate::context_client::redact(text),"timestamp":timestamp}));
            });
        }
    }
    Ok((turns, count, bytes))
}

pub(crate) fn remote_show(root: &Path, session: &str, turn: usize) -> Result<Detail> {
    let scope = MemoryScope { restricted: true, include_worktrees: false, locked_root: Some(root) };
    let roots = attribution_roots(root, None, None, scope);
    anyhow::ensure!(turn > 0, "Invalid memory turn");
    for doc in sync_documents(root, false)? {
        if doc.id() == session && doc.source != "custom" {
            crate::context_client::settings::no_links(&doc.path)?;
            let result = detail(root, &doc, &roots, &mut aliases::Cache::new(), true, turn - 1..turn, false)
                .ok_or_else(|| anyhow::anyhow!("Unavailable project memory reference"))?;
            anyhow::ensure!(result.turns.len() == 1, "Memory turn is outside this session");
            return Ok(result);
        }
    }
    bail!("Unavailable project memory reference")
}

pub(crate) fn sync_sessions(
    root: &Path,
    keel_only: bool,
    include_worktrees: bool,
    cursors: &mut std::collections::BTreeMap<String, SyncCursor>,
) -> Result<Vec<Value>> {
    let scope = MemoryScope { restricted: true, include_worktrees, locked_root: Some(root) };
    let roots = attribution_roots(root, None, None, scope);
    let mut cache = aliases::Cache::new();
    let mut result = Vec::new();
    for doc in sync_documents(root, keel_only)? {
        if doc.source == "custom" { continue; }
        if crate::context_client::settings::no_links(&doc.path).is_err() { continue; }
        let Ok(metadata) = doc.path.metadata() else { continue };
        let id = doc.id();
        let previous = cursors.get(&id).cloned().unwrap_or_default();
        if previous.byte_offset == metadata.len() && previous.modified_ms == doc.modified_ms { continue; }
        let start = if metadata.len() > previous.byte_offset && doc.source != "keel" { previous.last_synced_turn } else { 0 };
        let Some(detail) = detail(root, &doc, &roots, &mut cache, true, start..usize::MAX, false) else { continue };
        let mut turns: Vec<_> = detail.turns.iter().enumerate().map(|(index, turn)| json!({
            "turnNo": start + index + 1, "role": turn.role,
            "text": crate::context_client::redact(&turn.text), "timestamp": turn.timestamp
        })).collect();
        let mut count = detail.summary.turn_count;
        let mut offset = metadata.len();
        if doc.source != "keel" && doc.path.extension().is_some_and(|extension| extension == "jsonl") {
            (turns, count, offset) = sync_tail(&doc, if start == 0 { 0 } else { previous.byte_offset }, start)?;
        }
        if !turns.is_empty() {
            result.push(json!({"source": doc.source, "sessionKey": id,
                "title": crate::context_client::redact(&detail.summary.title), "fromTurn": start + 1, "turns": turns}));
        }
        cursors.insert(id, SyncCursor { last_synced_turn: count, byte_offset: offset, modified_ms: doc.modified_ms });
    }
    Ok(result)
}

fn detail(
    root: &Path,
    doc: &Document,
    roots: &AttributionRoots,
    cache: &mut aliases::Cache,
    project_only: bool,
    window: std::ops::Range<usize>,
    linked: bool,
) -> Option<Detail> {
    let mut turns = Vec::new();
    let mut count = 0;
    let mut first_user = false;
    let mut name = String::new();
    let project = read_document(
        doc,
        roots,
        cache,
        !window.is_empty(),
        |role, text, stamp| {
            if window.contains(&count) {
                turns.push(Turn {
                    role,
                    text: text.to_owned(),
                    timestamp: stamp.map(str::to_owned),
                });
            }
            if count == 0 || (role == "user" && !first_user) {
                let candidate = title(text, &doc.path);
                if !candidate.starts_with("AGENTS.md instructions for ")
                    && !candidate.starts_with("<environment_context>")
                {
                    name = candidate;
                    first_user = role == "user";
                }
            }
            count += 1;
        },
    )?;
    (count != 0 && (!project_only || project)).then(|| Detail {
        turns,
        start_turn: None,
        summary: Session {
            id: doc.id(),
            source: doc.source,
            file: if linked {
                display(&doc.path)
            } else {
                doc.file(root)
            },
            title: if name.is_empty() {
                title("", &doc.path)
            } else {
                name
            },
            updated_at: DateTime::from_timestamp_millis(doc.modified_ms)
                .unwrap_or(DateTime::UNIX_EPOCH)
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            turn_count: count,
            root: doc.root.as_deref().map(display),
        },
    })
}

#[cfg(test)]
pub(crate) fn sessions(
    root: &Path,
    source: Option<&str>,
    limit: usize,
    project: bool,
) -> Result<Vec<Session>> {
    sessions_with_scope(root, &[], source, limit, project, MemoryScope::default())
}

#[cfg(test)]
pub(crate) fn sessions_linked(
    root: &Path,
    roots: &[PathBuf],
    source: Option<&str>,
    limit: usize,
) -> Result<Vec<Session>> {
    sessions_with_scope(root, roots, source, limit, true, MemoryScope::default())
}

pub(crate) fn sessions_with_scope(
    root: &Path,
    repos: &[PathBuf],
    source: Option<&str>,
    limit: usize,
    project: bool,
    scope: MemoryScope<'_>,
) -> Result<Vec<Session>> {
    validate_source(source)?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let linked = (!repos.is_empty()).then_some(repos);
    let project = project || linked.is_some();
    let roots = if project {
        attribution_roots(root, linked, source, scope)
    } else {
        AttributionRoots::default()
    };
    let mut cache = aliases::Cache::new();
    let mut best: Vec<(i64, Session)> = Vec::new();
    let mut seen = HashSet::new();
    for doc in selected_documents(root, linked, source, scope.restricted)? {
        if !seen.insert((doc.source, doc.path.clone())) {
            continue;
        }
        if best.len() == limit
            && best
                .last()
                .is_some_and(|(modified, _)| doc.modified_ms < *modified)
        {
            continue;
        }
        if let Some(Detail { summary, .. }) = detail(
            root,
            &doc,
            &roots,
            &mut cache,
            project,
            0..0,
            linked.is_some(),
        ) {
            let index = best.partition_point(|(modified, current)| {
                *modified > doc.modified_ms
                    || (*modified == doc.modified_ms && current.file <= summary.file)
            });
            if index < limit {
                best.insert(index, (doc.modified_ms, summary));
                if best.len() > limit {
                    best.pop();
                }
            }
        }
    }
    Ok(best.into_iter().map(|(_, summary)| summary).collect())
}

pub(crate) struct Window {
    turns: std::ops::Range<usize>,
    around: Option<usize>,
}

impl Window {
    pub fn new(
        limit: usize,
        around: Option<usize>,
        before: Option<usize>,
        after: Option<usize>,
    ) -> Result<Self> {
        let turns = if let Some(center) = around {
            anyhow::ensure!(center > 0, "around is a 1-based turn number");
            (center - 1).saturating_sub(before.unwrap_or(3))
                ..center.saturating_add(after.unwrap_or(3))
        } else {
            anyhow::ensure!(
                before.is_none() && after.is_none(),
                "before and after require around"
            );
            0..limit
        };
        Ok(Self { turns, around })
    }
}

pub(crate) fn show(
    root: &Path,
    id: &str,
    window: Window,
    projects: Option<&[PathBuf]>,
    scope: MemoryScope<'_>,
) -> Result<Detail> {
    let linked = projects.filter(|p| !p.is_empty());
    let roots = if projects.is_some() {
        attribution_roots(root, linked, None, scope)
    } else {
        AttributionRoots::default()
    };
    let mut cache = aliases::Cache::new();
    let mut found = None;
    let mut ambiguous = false;
    let mut seen = HashSet::new();
    for doc in selected_documents(root, linked, None, scope.restricted)? {
        let key = doc.id();
        if key.ends_with(id)
            && seen.insert((doc.source, doc.path.clone()))
            && let Some(result) = detail(
                root,
                &doc,
                &roots,
                &mut cache,
                projects.is_some(),
                window.turns.clone(),
                linked.is_some(),
            )
        {
            if key == id {
                found = Some(result);
                ambiguous = false;
                break;
            }
            ambiguous |= found.is_some();
            found = Some(result);
        }
    }
    if ambiguous {
        bail!("Ambiguous memory session ID: {id}")
    }
    let mut result = found.ok_or_else(|| anyhow::anyhow!("Memory session not found: {id}"))?;
    if let Some(turn) = window.around {
        anyhow::ensure!(
            turn <= result.summary.turn_count,
            "Turn {turn} is outside this session"
        );
        result.start_turn = Some(window.turns.start + 1);
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq)]
struct MatchStats {
    counts: Vec<usize>,
    length: usize,
    phrases: usize,
    proximity: f64,
    center: usize,
}

fn cjk(ch: char) -> bool {
    matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' |
        '\u{ac00}'..='\u{d7a3}' | '\u{20000}'..='\u{3134f}')
}

fn ascii_tokens(text: &str, mut emit: impl FnMut(usize, &str)) -> usize {
    let bytes = text.as_bytes();
    let mut length = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        let mut split = i;
        i += 1;
        while i < bytes.len() {
            let current = bytes[i];
            let next = bytes.get(i + 1);
            if matches!(current, b'_' | b'-' | b'/' | b'\\')
                && next.is_some_and(u8::is_ascii_alphanumeric)
            {
                emit(split, &text[split..i]);
                length += 1;
                split = i + 1;
                i += 2;
                continue;
            }
            if !current.is_ascii_alphanumeric() {
                break;
            }
            if current.is_ascii_uppercase()
                && (!bytes[i - 1].is_ascii_uppercase() || next.is_some_and(u8::is_ascii_lowercase))
            {
                emit(split, &text[split..i]);
                split = i;
                length += 1;
            }
            i += 1;
        }
        emit(split, &text[split..i]);
        if split != start {
            emit(start, &text[start..i]);
        }
        length += 1;
    }
    length
}

fn tokens(text: &str, mut emit: impl FnMut(usize, &str)) -> usize {
    if text.is_ascii() {
        return ascii_tokens(text, emit);
    }
    let units: Vec<_> = text.char_indices().collect();
    let end = |i: usize| units.get(i).map_or(text.len(), |&(offset, _)| offset);
    let mut i = 0;
    let mut length = 0;
    while i < units.len() {
        let (_, ch) = units[i];
        if cjk(ch) {
            let next = i + 1;
            if units.get(next).is_some_and(|&(_, next)| cjk(next)) {
                emit(end(i), &text[end(i)..end(i + 2)]);
            } else if i == 0 || !cjk(units[i - 1].1) {
                emit(end(i), &text[end(i)..end(next)]);
            }
            i = next;
            length += 1;
        } else if ch.is_alphanumeric() {
            let start = i;
            let mut split = i;
            i += 1;
            while i < units.len() {
                let (_, current) = units[i];
                if matches!(current, '_' | '-' | '/' | '\\')
                    && units
                        .get(i + 1)
                        .is_some_and(|&(_, next)| next.is_alphanumeric() && !cjk(next))
                {
                    emit(end(split), &text[end(split)..end(i)]);
                    length += 1;
                    i += 1;
                    split = i;
                    i += 1;
                    continue;
                }
                if !current.is_alphanumeric() || cjk(current) {
                    break;
                }
                let previous = units[i - 1].1;
                let acronym = previous.is_uppercase()
                    && units
                        .get(i + 1)
                        .is_some_and(|&(_, next)| next.is_lowercase());
                if current.is_uppercase()
                    && (previous.is_lowercase() || previous.is_numeric() || acronym)
                {
                    emit(end(split), &text[end(split)..end(i)]);
                    split = i;
                    length += 1;
                }
                i += 1;
            }
            emit(end(split), &text[end(split)..end(i)]);
            if split != start {
                emit(end(start), &text[end(start)..end(i)]);
            }
            length += 1;
        } else {
            i += 1;
        }
    }
    length
}

#[derive(Default)]
struct Query {
    terms: Vec<String>,
    phrases: Vec<String>,
}

fn add_terms(text: &str, query: &mut Query) {
    tokens(text, |_, term| {
        let term = term.to_lowercase();
        if !query.terms.contains(&term) {
            query.terms.push(term);
        }
    });
}

fn parse_query(text: &str) -> Query {
    let mut query = Query::default();
    for (index, section) in text.split('"').enumerate() {
        if index % 2 == 0 {
            add_terms(section, &mut query);
        } else {
            let phrase = trim(section);
            if !phrase.is_empty() {
                query.phrases.push(phrase.to_lowercase());
            }
        }
    }
    query
}

fn phrase_boundary(text: &str, offset: usize, phrase: &str) -> bool {
    let word = |ch: char| ch.is_alphanumeric() && !cjk(ch);
    let leading = phrase.chars().next().is_some_and(word);
    let trailing = phrase.chars().next_back().is_some_and(word);
    (!leading || !text[..offset].chars().next_back().is_some_and(word))
        && (!trailing
            || !text[offset + phrase.len()..]
                .chars()
                .next()
                .is_some_and(word))
}

/// Search folded text, then project only whole-scalar boundaries into the original.
/// In particular, one character can lowercase to two scalars (for example İ).
struct FoldedText {
    lower: String,
    // ASCII uses byte-for-byte offsets, so needs no projection table.
    boundaries: Vec<(usize, usize)>,
}

impl FoldedText {
    fn new(text: &str) -> Self {
        let lower = text.to_lowercase();
        let mut boundaries = Vec::new();
        if !text.is_ascii() {
            let mut offsets = lower
                .char_indices()
                .map(|(offset, _)| offset)
                .chain(std::iter::once(lower.len()));
            for (original, ch) in text.char_indices() {
                // String lowering can choose a contextual spelling (Greek sigma),
                // but it emits the same number of scalars as lowering that char.
                let start = offsets
                    .next()
                    .expect("a scalar produces at least one lowercase scalar");
                boundaries.push((start, original));
                for _ in 1..ch.to_lowercase().count() {
                    offsets.next();
                }
            }
            boundaries.push((lower.len(), text.len()));
        }
        Self { lower, boundaries }
    }

    fn original_boundary(&self, folded: usize) -> Option<usize> {
        if self.boundaries.is_empty() {
            return Some(folded);
        }
        self.boundaries
            .binary_search_by_key(&folded, |&(start, _)| start)
            .ok()
            .map(|index| self.boundaries[index].1)
    }

    fn phrase_ranges<'a>(&'a self, phrase: &'a str) -> impl Iterator<Item = [usize; 2]> + 'a {
        self.lower
            .match_indices(phrase)
            .filter_map(move |(offset, _)| {
                if !phrase_boundary(&self.lower, offset, phrase) {
                    return None;
                }
                // Never match only part of a multi-scalar lowercase expansion.
                Some([
                    self.original_boundary(offset)?,
                    self.original_boundary(offset + phrase.len())?,
                ])
            })
    }
}

fn analyze(text: &str, query: &Query) -> MatchStats {
    let mut occurrences = Vec::new();
    let mut counts = vec![0; query.terms.len() + query.phrases.len()];
    let mut phrases = 0;
    let length = tokens(text, |offset, token| {
        let lower = if token.is_ascii() && !token.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Borrowed(token)
        } else {
            Cow::Owned(token.to_lowercase())
        };
        for (index, term) in query.terms.iter().enumerate() {
            if lower.starts_with(term) && counts[index] < 24 {
                counts[index] += 1;
                occurrences.push((offset, index));
            }
        }
    });
    if !query.phrases.is_empty() {
        let folded = FoldedText::new(text);
        for (index, phrase) in query.phrases.iter().enumerate() {
            for [offset, _] in folded.phrase_ranges(phrase).take(24) {
                let slot = query.terms.len() + index;
                counts[slot] += 1;
                phrases += 1;
                occurrences.push((offset, slot));
            }
        }
    }
    occurrences.sort_unstable();
    let mut active = vec![0usize; counts.len()];
    let (mut left, mut distinct, mut best, mut width, mut center) = (0, 0, 0usize, usize::MAX, 0);
    for &(offset, index) in &occurrences {
        if active[index] == 0 {
            distinct += 1;
        }
        active[index] += 1;
        while offset - occurrences[left].0 > 140
            || (left < occurrences.len() && active[occurrences[left].1] > 1)
        {
            let old = occurrences[left].1;
            active[old] -= 1;
            if active[old] == 0 {
                distinct -= 1;
            }
            left += 1;
        }
        let span = offset - occurrences[left].0;
        if distinct > best || (distinct == best && span < width) {
            best = distinct;
            width = span;
            center = occurrences[left].0 + span / 2;
        }
    }
    MatchStats {
        counts,
        length,
        phrases,
        proximity: best.saturating_sub(1) as f64 / (1.0 + width as f64 / 50.0),
        center,
    }
}

struct Excerpt {
    raw: String,
    before: bool,
    after: bool,
}

impl Excerpt {
    fn render(&self) -> String {
        let clean = clean_text(&self.raw);
        format!(
            "{}{clean}{}",
            if self.before { "..." } else { "" },
            if self.after { "..." } else { "" }
        )
    }
}

fn snippet(text: &str, mut offset: usize) -> Excerpt {
    if text.is_ascii() {
        let start = offset.saturating_sub(120);
        let end = (offset + 120).min(text.len());
        return Excerpt {
            raw: text[start..end].to_owned(),
            before: start != 0,
            after: end != text.len(),
        };
    }
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let start = text[..offset]
        .char_indices()
        .rev()
        .nth(119)
        .map_or(0, |(index, _)| index);
    let end = text[offset..]
        .char_indices()
        .nth(120)
        .map_or(text.len(), |(index, _)| offset + index);
    Excerpt {
        raw: text[start..end].to_owned(),
        before: start != 0,
        after: end != text.len(),
    }
}

fn clean_text(text: &str) -> String {
    static ESCAPES: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\\([[:punct:] ])|&([A-Za-z]+|#[0-9]+|#[xX][0-9a-fA-F]+);").unwrap()
    });
    let text = ESCAPES.replace_all(text, |caps: &regex::Captures<'_>| {
        if let Some(escape) = caps.get(1) {
            return escape.as_str().to_owned();
        }
        let entity = &caps[2];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => match entity.strip_prefix('#') {
                Some(s) if s.starts_with(['x', 'X']) => u32::from_str_radix(&s[1..], 16)
                    .ok()
                    .and_then(char::from_u32),
                Some(s) => s.parse().ok().and_then(char::from_u32),
                None => None,
            },
        };
        decoded.map_or_else(|| caps[0].to_owned(), |ch| ch.to_string())
    });
    text.split(js_whitespace)
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn score(stats: &MatchStats, idf: &[f64], average: f64, recency: f64, project: bool) -> u32 {
    let length = stats.length as f64 / average.max(1.0);
    let bm25: f64 = stats
        .counts
        .iter()
        .zip(idf)
        .map(|(&tf, &idf)| {
            let tf = tf as f64;
            idf * (tf * 2.2) / (tf + 1.2 * (0.25 + 0.75 * length))
        })
        .sum();
    ((bm25
        + 0.4 * stats.proximity
        + 0.6 * stats.phrases.min(3) as f64
        + recency
        + if project { 5.0 } else { 0.0 })
        * 1000.0)
        .round() as u32
}

fn highlights(text: &str, query: &Query) -> Vec<[usize; 2]> {
    let mut spans = Vec::new();
    tokens(text, |index, token| {
        if query
            .terms
            .iter()
            .any(|term| token.to_lowercase().starts_with(term))
        {
            spans.push([index, index + token.len()]);
        }
    });
    if !query.phrases.is_empty() {
        let folded = FoldedText::new(text);
        for phrase in &query.phrases {
            spans.extend(folded.phrase_ranges(phrase));
        }
    }
    spans.sort_unstable();
    let mut merged: Vec<[usize; 2]> = Vec::new();
    for [start, end] in spans {
        if let Some(last) = merged.last_mut()
            && start <= last[1]
        {
            last[1] = last[1].max(end);
        } else {
            merged.push([start, end]);
        }
    }
    if !merged.is_empty() && !text.is_ascii() {
        let boundaries: Vec<_> = text
            .char_indices()
            .map(|(offset, _)| offset)
            .chain(std::iter::once(text.len()))
            .collect();
        for [start, end] in &mut merged {
            *start = boundaries
                .binary_search(start)
                .expect("start must be a scalar boundary");
            *end = boundaries
                .binary_search(end)
                .expect("end must be a scalar boundary");
        }
    }
    merged
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hit {
    turn: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    knowledge: Option<Value>,
    session_id: String,
    source: &'static str,
    file: String,
    role: &'static str,
    score: f64,
    matches: Vec<[usize; 2]>,
    snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<String>,
}

fn skip_search_options(args: &str) -> (&str, bool) {
    // Echo detection works on lowercase text, including the CLI's `-C`.
    static OPTION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r#"^(?:--json|--include-active|(?:-c|-n|--root|--scope|--source|--limit|--exclude-session|--since|--role|--per-session)"#,
            r#"(?:=|[ \t]+)(?:"[^"\r\n]*"|'[^'\r\n]*'|[^ \t\r\n`"']+))[ \t]+"#,
        ))
        .unwrap()
    });
    let mut args = args.trim_start_matches([' ', '\t']);
    while let Some(option) = OPTION.find(args) {
        args = &args[option.end()..];
    }
    if let Some(rest) = args
        .strip_prefix("--")
        .filter(|rest| rest.starts_with([' ', '\t']))
    {
        (rest.trim_start_matches([' ', '\t']), true)
    } else {
        (args, false)
    }
}

// Match command-shaped turns or invocations of this query, not bare mentions in prose.
fn search_echo(lower: &str, terms: &[&str]) -> bool {
    static CALL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?-u)\b(?:keel(?:\.exe)?[ \t]+mem[ \t]+search|[\w-]*keel_mem_search)\b")
            .unwrap()
    });
    let same_query = |value: &str| {
        value
            .split(js_whitespace)
            .filter(|term| !term.is_empty())
            .eq(terms.iter().copied())
    };
    CALL.find_iter(lower).any(|call| {
        let prefix = &lower[..call.start()];
        let args = &lower[call.end()..];
        let starts_turn = prefix
            .chars()
            .all(|ch| js_whitespace(ch) || "`$>\"'".contains(ch));
        if call.as_str().ends_with("keel_mem_search") {
            return (starts_turn && args.trim_start().starts_with(['(', '{']))
                || args
                    .split_once("\"query\"")
                    .and_then(|(_, field)| field.trim_start().strip_prefix(':'))
                    .and_then(|value| {
                        serde_json::Deserializer::from_str(value)
                            .into_iter::<String>()
                            .next()?
                            .ok()
                    })
                    .is_some_and(|query| same_query(&query.to_lowercase()));
        }
        let (args, positional_only) = skip_search_options(args);
        if let Some(quote @ ('\'' | '"')) = args.chars().next() {
            return args[1..].split_once(quote).is_some_and(|(query, tail)| {
                let tail = trim(tail).trim_end_matches('`');
                same_query(query) || (starts_turn && (tail.is_empty() || tail.starts_with('-')))
            });
        }
        let (args, after) = args.split_once(['`', '\r', '\n']).unwrap_or((args, ""));
        let query = if positional_only {
            trim(args)
        } else {
            trim(args.split(" -").next().unwrap_or(args))
        };
        same_query(query)
            || (starts_turn
                && !query.is_empty()
                && !query.contains(js_whitespace)
                && trim(after).is_empty())
    })
}

pub(crate) struct SearchOptions<'a> {
    pub current: bool,
    pub source: Option<&'a str>,
    pub limit: usize,
    pub project_only: bool,
    pub exclude_sessions: &'a [&'a str],
    pub include_active: bool,
    pub since: Option<&'a str>,
    pub role: Option<&'a str>,
    pub per_session: usize,
}

fn date_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.timestamp_millis())
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
                .ok()
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|date| date.and_utc().timestamp_millis())
        })
}

fn since_ms(value: &str, now: i64) -> Result<i64> {
    if let Some(date) = date_ms(value) {
        return Ok(date);
    }
    let split = value
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(value.len());
    let multiplier = match &value[split..] {
        "s" => 1i64,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        "w" => 604800,
        _ => bail!("Invalid --since value: use YYYY-MM-DD, RFC3339, or a duration such as 7d"),
    };
    value[..split]
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_mul(multiplier))
        .and_then(|seconds| seconds.checked_mul(1000))
        .and_then(|ms| now.checked_sub(ms))
        .ok_or_else(|| anyhow::anyhow!("Invalid --since duration"))
}

struct Candidate {
    knowledge: Option<Value>,
    role: &'static str,
    relevance: MatchStats,
    snippet: Excerpt,
    timestamp: Option<String>,
    effective_ms: i64,
    project: bool,
    document: usize,
    turn: usize,
}

struct Corpus {
    turns: usize,
    length: usize,
    df: Vec<usize>,
    hits: Vec<Candidate>,
}

impl Corpus {
    fn new(terms: usize) -> Self {
        Self {
            turns: 0,
            length: 0,
            df: vec![0; terms],
            hits: Vec::new(),
        }
    }
}

struct SearchContext<'a> {
    roots: &'a AttributionRoots,
    query: &'a Query,
    echo_terms: &'a [&'a str],
    options: &'a SearchOptions<'a>,
    since: Option<i64>,
}

fn scan_one(
    doc: &Document,
    order: usize,
    context: &SearchContext<'_>,
    corpus: &mut Corpus,
    cache: &mut aliases::Cache,
) {
    let mut turn = 0;
    let first = corpus.hits.len();
    // Gemini visits messages as it parses them. Do not commit any contribution
    // until the entire object and trailing input have been validated.
    let staged = context.options.project_only || doc.source == "gemini";
    let mut df = if staged {
        vec![0; corpus.df.len()]
    } else {
        Vec::new()
    };
    let counts = if staged { &mut df } else { &mut corpus.df };
    let (mut total, mut size) = (0, 0);
    let Some(project) = read_document(doc, context.roots, cache, true, |role, text, timestamp| {
        turn += 1;
        if context.options.role.is_some_and(|filter| filter != role) {
            return;
        }
        let effective_ms = || timestamp.and_then(date_ms).unwrap_or(doc.modified_ms);
        if context
            .since
            .is_some_and(|threshold| effective_ms() < threshold)
            || (role != "artifact"
                && text
                    .as_bytes()
                    .windows(4)
                    .any(|bytes| bytes.eq_ignore_ascii_case(b"keel"))
                && search_echo(&text.to_lowercase(), context.echo_terms))
        {
            return;
        }
        let relevance = analyze(text, context.query);
        total += 1;
        size += relevance.length;
        for (seen, &count) in counts.iter_mut().zip(&relevance.counts) {
            *seen += usize::from(count != 0);
        }
        if relevance.counts.iter().all(|&count| count == 0) {
            return;
        }
        let snippet = snippet(text, relevance.center);
        let knowledge = if doc.source != "keel" {
            None
        } else if doc.path.ancestors().any(|p| p.ends_with(".keel/rules")) {
            Some(crate::rules::knowledge(text))
        } else {
            Some(json!({"kind":"task","authority":"historical"}))
        };
        corpus.hits.push(Candidate {
            knowledge,
            role,
            relevance,
            snippet,
            timestamp: timestamp.map(str::to_owned),
            effective_ms: effective_ms(),
            project: false,
            document: order,
            turn,
        });
    }) else {
        corpus.hits.truncate(first);
        return;
    };
    if context.options.project_only && !project {
        corpus.hits.truncate(first);
        return;
    }
    for (target, count) in corpus.df.iter_mut().zip(df) {
        *target += count;
    }
    corpus.turns += total;
    corpus.length += size;
    for hit in &mut corpus.hits[first..] {
        hit.project = project;
    }
}

#[cfg(test)]
pub(crate) fn search(root: &Path, query: &str, options: SearchOptions<'_>) -> Result<Vec<Hit>> {
    search_with_scope(root, &[], query, options, MemoryScope::default())
}

#[cfg(test)]
pub(crate) fn search_linked(
    root: &Path,
    roots: &[PathBuf],
    query: &str,
    options: SearchOptions<'_>,
) -> Result<Vec<Hit>> {
    search_with_scope(root, roots, query, options, MemoryScope::default())
}

pub(crate) fn search_with_scope(
    root: &Path,
    repos: &[PathBuf],
    query: &str,
    mut options: SearchOptions<'_>,
    scope: MemoryScope<'_>,
) -> Result<Vec<Hit>> {
    validate_source(options.source)?;
    let linked = (!repos.is_empty()).then_some(repos);
    options.project_only |= linked.is_some();
    if options.per_session == 0 {
        bail!("--per-session must be at least 1");
    }
    if options
        .role
        .is_some_and(|role| !matches!(role, "user" | "assistant" | "artifact"))
    {
        bail!("Invalid --role: expected user, assistant, or artifact");
    }
    let now = Utc::now().timestamp_millis();
    let since = options
        .since
        .map(|value| since_ms(value, now))
        .transpose()?;
    let parsed_query = parse_query(query);
    let term_count = parsed_query.terms.len() + parsed_query.phrases.len();
    if term_count == 0 || options.limit == 0 {
        return Ok(Vec::new());
    }
    let lower = query.to_lowercase().replace('"', "");
    let echo_terms: Vec<_> = lower
        .split(js_whitespace)
        .filter(|term| !term.is_empty())
        .collect();
    let active = if options.include_active {
        Vec::new()
    } else {
        ACTIVE_SESSION_VARS
            .into_iter()
            .filter_map(|var| env::var(var).ok())
            .collect::<Vec<_>>()
    };
    let explicit = options
        .exclude_sessions
        .iter()
        .copied()
        .map(trim)
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    let mut transcripts = explicit.clone();
    transcripts.extend(active.iter().map(|id| trim(id)).filter(|id| !id.is_empty()));
    let roots = attribution_roots(root, linked, options.source, scope);
    let mut seen_documents = HashSet::new();
    let documents: Vec<_> = selected_documents(root, linked, options.source, scope.restricted)?
        .filter(|doc| seen_documents.insert((doc.source, doc.path.clone())))
        .filter(|doc| {
            let artifact = doc.path.extension().is_some_and(|ext| ext == "md");
            let selectors = if artifact { &explicit } else { &transcripts };
            if selectors.is_empty() {
                return true;
            }
            let id = doc.id();
            let stem = doc.path.file_stem().unwrap_or_default().to_string_lossy();
            !selectors
                .iter()
                .any(|selector| id.ends_with(selector) || (!artifact && stem.contains(selector)))
        })
        .collect();
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(documents.len().div_ceil(16))
        .max(1);
    let cursor = std::sync::atomic::AtomicUsize::new(0);
    let context = SearchContext {
        roots: &roots,
        query: &parsed_query,
        echo_terms: &echo_terms,
        options: &options,
        since,
    };
    let mut corpus = Corpus::new(term_count);
    let scan = || {
        let mut output = Corpus::new(term_count);
        let mut cache = aliases::Cache::new();
        loop {
            let order = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(doc) = documents.get(order) else {
                break;
            };
            scan_one(doc, order, &context, &mut output, &mut cache);
        }
        output
    };
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 1..workers {
            handles.push(scope.spawn(scan));
        }
        for worker in std::iter::once(scan()).chain(
            handles
                .into_iter()
                .map(|handle| handle.join().expect("search worker panicked")),
        ) {
            corpus.turns += worker.turns;
            corpus.length += worker.length;
            for (total, local) in corpus.df.iter_mut().zip(worker.df) {
                *total += local;
            }
            corpus.hits.extend(worker.hits);
        }
    });
    let idf: Vec<_> = corpus
        .df
        .into_iter()
        .map(|df| ((corpus.turns as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln_1p())
        .collect();
    let newest = corpus
        .hits
        .iter()
        .map(|hit| hit.effective_ms)
        .max()
        .unwrap_or_default();
    let average = corpus.length as f64 / corpus.turns.max(1) as f64;
    let mut result: Vec<_> = corpus
        .hits
        .into_iter()
        .map(|hit| {
            let age_days = (newest as f64 - hit.effective_ms as f64) / 86_400_000.0;
            let boost = 0.12 / (1.0 + age_days / 30.0);
            let confidence = score(
                &hit.relevance,
                &idf,
                average,
                boost,
                hit.project && !options.project_only,
            );
            (confidence, hit)
        })
        .collect();
    result.sort_unstable_by(|(score_a, a), (score_b, b)| {
        score_b
            .cmp(score_a)
            .then_with(|| b.effective_ms.cmp(&a.effective_ms))
            .then_with(|| documents[a.document].path.cmp(&documents[b.document].path))
            .then_with(|| a.document.cmp(&b.document))
            .then_with(|| a.turn.cmp(&b.turn))
    });
    if options.current {
        // Keep relevance order within each class, without rewriting BM25 scores.
        result.sort_by_key(|(_, hit)| match &hit.knowledge {
            Some(k) if k["status"] == "active" => 0,
            Some(k) if k["status"] == "superseded" => 2,
            _ => 1,
        });
    }
    let mut picked = std::collections::HashMap::new();
    let mut duplicate = HashSet::new();
    Ok(result
        .into_iter()
        .filter_map(|(score, hit)| {
            let doc = &documents[hit.document];
            let id = doc.id();
            let count = picked.entry(id.clone()).or_insert(0);
            if *count >= options.per_session || !duplicate.insert((id.clone(), hit.turn)) {
                return None;
            }
            *count += 1;
            let snippet = hit.snippet.render();
            Some(Hit {
                turn: hit.turn,
                knowledge: hit.knowledge,
                session_id: id,
                source: doc.source,
                file: if linked.is_some() {
                    display(&doc.path)
                } else {
                    doc.file(root)
                },
                role: hit.role,
                score: f64::from(score) / 1000.0,
                matches: highlights(&snippet, &parsed_query),
                snippet,
                timestamp: hit.timestamp,
                root: doc.root.as_deref().map(display),
            })
        })
        .take(options.limit)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn directory_needles_allow_command_keys_encoded_names_and_filesystem_roots() {
        let doc = synthetic_doc();
        let roots = AttributionRoots::new(
            vec!["c:/work/repo".into(), "d:/开发 kit".into(), "/".into()],
            None,
        );
        let mut rate = Attribution::new(&roots, &doc);
        let mut cache = aliases::Cache::new();
        for frame in [
            r#"{"type":"tool_call","input":{"cwd":"C:/Work/Repo","CommandLine":"keel -C C:/Work/Repo mem search 'marker'"}}"#,
            r#"{"type":"tool_call","input":{"cwd":"C:/Work/Repo","cmd-line":["keel.exe","-C","C:/Work/Repo","mem","search","marker"]}}"#,
        ] {
            rate.observe_line(frame, &mut cache);
            assert!(!rate.any(), "{frame}");
        }
        rate.observe_line(
            r#"{"type":"tool_call","Command_Line":"git -C C:/Work/rEpO status"}"#,
            &mut cache,
        );
        assert!(rate.matched[0]);
        rate.observe_line(
            r#"{"type":"tool_call","input":{"uri":"file:///D:/%E5%BC%80%E5%8F%91%20Kit/main.rs"}}"#,
            &mut cache,
        );
        assert!(rate.matched[1]);
        rate.observe_line(r#"{"cwd":"/folder-without-a-needle"}"#, &mut cache);
        assert!(rate.matched[2]);

        let root = AttributionRoots::new(vec!["d:/开发 kit".into()], None);
        let mut rate = Attribution::new(&root, &doc);
        rate.observe_line(r#"{"cwd":"D:/\u5f00\u53d1 Kit/src"}"#, &mut cache);
        assert!(rate.any());

        let root = AttributionRoots::new(vec!["c:/work/repo".into()], None);
        let rate = Attribution::new(&root, &doc);
        assert!(!rate.might_match(r#"{"type":"tool_call","input":{"path":"C:/other/notes"}}"#));
    }

    fn synthetic_doc() -> Document {
        Document {
            source: "codex",
            path: PathBuf::from("unused-synthetic.jsonl"),
            root: None,
            modified_ms: 0,
            claude_dir: None,
        }
    }

    #[test]
    fn aliases_resolve_locally_and_remain_fenced() {
        let temp = tempfile::tempdir().unwrap();
        // Anchor the intentional links below a physical parent. macOS temp paths
        // may already pass through the system /var -> /private/var alias.
        let base = crate::paths::canonicalize(temp.path()).unwrap();
        let root = base.join("parent/actual project");
        let parent = root.parent().unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        let alias_parent = base.join("alias_parent");
        let alias_root = parent.join("different_name");
        #[cfg(unix)]
        let link = |from: &Path, to: &Path| std::os::unix::fs::symlink(from, to).unwrap();
        #[cfg(windows)]
        let link = |from: &Path, to: &Path| {
            if std::os::windows::fs::symlink_dir(from, to).is_err() {
                // NTFS junctions are supported without developer-mode or
                // symlink privileges. Both operands are synthetic temp paths.
                assert!(
                    std::process::Command::new("cmd")
                        .args(["/D", "/C", "mklink", "/J"])
                        .arg(to)
                        .arg(from)
                        .output()
                        .unwrap()
                        .status
                        .success()
                );
            }
        };
        link(parent, &alias_parent);
        link(&root, &alias_root);
        let canonical = canonical_normalized_path(&root).unwrap();
        let roots = AttributionRoots::new(vec![canonical.clone()], None);
        let doc = synthetic_doc();
        let mut cache = aliases::Cache::new();
        for alias in [
            alias_parent.join("actual project/src"),
            alias_root.join("src"),
        ] {
            let frame = serde_json::json!({"type":"tool_call","input":{"path":alias}}).to_string();
            let mut rate = Attribution::new(&roots, &doc);
            rate.observe_line(&frame, &mut cache);
            assert!(rate.any(), "{frame}");
        }
        assert_eq!(cache.len(), 2);
        let locked = AttributionRoots::new(vec![canonical.clone()], Some(canonical));
        let mut rate = Attribution::new(&locked, &doc);
        rate.observe_line(
            &serde_json::json!({"cwd":alias_root}).to_string(),
            &mut aliases::Cache::new(),
        );
        assert!(!rate.any());
        assert!(
            aliases::resolve(r"\\server\share\folder", |_| panic!(
                "UNC reached the filesystem filter"
            ))
            .is_none()
        );
        assert!(
            aliases::resolve("file://server/share/folder", |_| panic!(
                "UNC URI reached the filesystem filter"
            ))
            .is_none()
        );
    }

    #[test]
    fn real_worktree_group_adds_only_transcript_roots_and_respects_lock() {
        let temp = tempfile::tempdir().unwrap();
        // Model transcripts written from the physical worktree roots. macOS
        // may spell the temp directory via a system symlink.
        let base = crate::paths::canonicalize(temp.path()).unwrap();
        let primary = base.join("primary");
        let sibling = base.join("sibling with spaces");
        fs::create_dir(&primary).unwrap();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(&primary)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(
                    "GIT_CONFIG_GLOBAL",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{:?}: {}",
                args,
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["-c", "init.templateDir=", "init", "-q"]);
        git(&[
            "-c",
            "user.name=Keel fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "fixture",
        ]);
        git(&[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            sibling.to_str().unwrap(),
        ]);
        let primary_path = canonical_normalized_path(&primary).unwrap();
        let sibling_path = canonical_normalized_path(&sibling).unwrap();
        let paths = |scope| {
            attribution_roots(&sibling, None, Some("codex"), scope)
                .targets
                .into_iter()
                .map(|item| item.path)
                .collect::<HashSet<_>>()
        };
        assert_eq!(
            paths(MemoryScope::default()),
            HashSet::from([primary_path, sibling_path.clone()])
        );
        assert_eq!(
            paths(MemoryScope {
                restricted: false,
                include_worktrees: false,
                locked_root: None
            }),
            HashSet::from([sibling_path.clone()])
        );
        assert_eq!(
            paths(MemoryScope {
                restricted: true,
                include_worktrees: true,
                locked_root: Some(&sibling)
            }),
            HashSet::from([sibling_path])
        );
        let docs = selected_documents(&sibling, None, Some("keel"), false)
            .unwrap()
            .collect::<Vec<_>>();
        assert!(docs.is_empty());
        fs::create_dir_all(primary.join(".keel/tasks/task")).unwrap();
        fs::write(
            primary.join(".keel/tasks/task/spec.md"),
            "must not scan sibling artifacts",
        )
        .unwrap();
        assert_eq!(
            selected_documents(&sibling, None, Some("keel"), false)
                .unwrap()
                .count(),
            0
        );
        let data = serde_json::json!({"cwd":primary}).to_string();
        let roots = attribution_roots(&sibling, None, Some("codex"), MemoryScope::default());
        let doc = synthetic_doc();
        let mut rate = Attribution::new(&roots, &doc);
        rate.observe_line(&data, &mut aliases::Cache::new());
        assert!(rate.any());
    }

    #[test]
    fn metadata_matches_components_across_path_styles_and_file_uris() {
        for value in [
            "C:\\Work\\Repo\\src",
            "file:///c%3A/WORK/Repo",
            "c:/work/other/../repo/",
        ] {
            assert_eq!(
                ownership(
                    &serde_json::json!({"metadata":{"workspace":{"uri":value}}}),
                    "c:/work/repo"
                ),
                Some(true)
            );
        }
        assert_eq!(
            ownership(
                &serde_json::json!({"payload":{"cwd":"C:/Work/Repo-other"}}),
                "c:/work/repo"
            ),
            Some(false)
        );
        assert_eq!(
            ownership(
                &serde_json::json!({"content":"/work/repo","cwd":"relative"}),
                "/work/repo"
            ),
            None
        );
        assert_eq!(
            ownership(
                &serde_json::json!({"workspaceFolders":[{"uri":"file:///somewhere"},{"uri":"file:///work/repo"}]}),
                "/work/repo"
            ),
            Some(true)
        );
    }

    #[test]
    fn rank_respects_boundaries_identifiers_and_cjk() {
        assert_eq!(analyze("navigate", &parse_query("gate")).counts, [0]);
        assert_eq!(analyze("verification", &parse_query("verif")).counts, [1]);
        for text in ["verifyGate", "verify_gate", "verify-gate", "verify/gate"] {
            assert!(
                analyze(text, &parse_query("verify gate"))
                    .counts
                    .iter()
                    .all(|n| *n > 0),
                "{text}"
            );
        }
        assert_eq!(
            analyze("今天执行超时验证", &parse_query("超时验证")).counts,
            [1, 1, 1]
        );
    }

    #[test]
    fn ascii_acceleration_matches_the_general_tokenizer() {
        for text in [
            "VerifyHTTPSGate",
            "p_Keep/timeOut",
            "test\\v2Gate -foo",
            "JSON.md foo--Bar 234Gate",
        ] {
            let run = |text: &str| {
                let mut collected = Vec::new();
                let length = tokens(text, |offset, token| {
                    collected.push((offset, token.to_owned()))
                });
                (length, collected)
            };
            assert_eq!(run(text), run(&format!("{text}\u{a0}")), "{text}");
        }
    }

    #[test]
    fn bm25_compensates_for_length_and_rewards_rare_and_near_matches() {
        let query = parse_query("common rare");
        let common = analyze("common", &query);
        let rare = analyze("rare", &query);
        assert!(
            score(&rare, &[0.1, 4.0], 2.0, 0.0, false)
                > score(&common, &[0.1, 4.0], 2.0, 0.0, false)
        );
        let near = analyze("common rare", &query);
        let distant = analyze(&format!("common {} rare", "a ".repeat(100)), &query);
        assert!(near.proximity > distant.proximity);
        assert!(
            score(&near, &[1.0, 1.0], 10.0, 0.0, false)
                > score(&distant, &[1.0, 1.0], 10.0, 0.0, false)
        );
    }

    #[test]
    fn source_validation_names_the_project_source_even_for_empty_searches() {
        let root = Path::new(".");
        let options = SearchOptions {
            current: false,
            source: Some("task"),
            limit: 0,
            project_only: false,
            exclude_sessions: &[],
            include_active: false,
            since: None,
            role: None,
            per_session: 1,
        };
        let message = search(root, "", options).err().unwrap().to_string();
        assert!(message.contains(&SOURCES.join(", ")));
        assert!(message.contains("Tasks and rules use `keel`"));
        assert!(sessions(root, Some("docs"), 0, false).is_err());
        assert!(validate_source(Some("")).is_ok());
    }

    #[test]
    fn ownership_paths_keep_posix_case_and_unc_namespace_separate() {
        assert!(!path_matches_root(
            &normalized_path("/work/Repo/src").unwrap(),
            "/work/repo"
        ));
        assert!(path_matches_root(
            &normalized_path(r"\\?\C:\WORK\Repo\src").unwrap(),
            "c:/work/repo"
        ));
        assert_eq!(
            normalized_path("file://host/share/Repo/src"),
            Some("//host/share/repo/src".into())
        );
        assert_eq!(
            normalized_path(r"\\?\UNC\HOST\SHARE\Repo\..\src"),
            Some("//host/share/src".into())
        );
        assert!(!path_matches_root(
            &normalized_path("file://host/share/repo/src").unwrap(),
            "/host/share/repo"
        ));
    }

    #[test]
    fn five_transcript_sources_collect_late_multiple_workspaces() {
        let temp = tempfile::tempdir().unwrap();
        let roots = ["c:/work/repo".to_owned(), "d:/sdk workspace".to_owned()];
        let frames = [
            (
                "claude",
                r#"{"cwd":"C:/work/wrong"}
{"message":{"role":"assistant","content":[{"type":"tool_use","name":"Read","input":{"file_path":"C:\\WORK\\repo\\lib.rs"}}]}}
{"message":{"role":"assistant","content":[{"type":"tool_use","name":"Read","input":{"uri":"file:///D:/sdk%20workspace/lib.rs"}}]}}"#,
            ),
            (
                "codex",
                r#"{"type":"session_meta","payload":{"cwd":"C:/work/wrong"}}
{"type":"response_item","payload":{"type":"function_call","name":"shell_command","arguments":"{\"command\":\"git -C 'D:/sdk workspace' status\"}"}}
{"type":"turn_context","payload":{"cwd":"C:/work/repo/src"}}"#,
            ),
            (
                "opencode",
                r#"{"cwd":"C:/work/wrong"}
{"type":"tool","tool":"read","state":{"input":{"filePath":"C:/work/repo/src"}}}
{"tool_calls":[{"function":{"name":"read","arguments":{"paths":["D:/sdk workspace/lib.rs"]}}}]}"#,
            ),
            (
                "antigravity",
                r#"{"type":"USER_INPUT","cwd":"C:/work/wrong","content":"hello"}
{"type":"TOOL_CALL","content":{"name":"read_file","arguments":{"absolute_path":"D:/sdk workspace/lib.rs"}}}
{"type":"TOOL_CALL","content":{"name":"read_file","arguments":{"root":"C:/work/repo"}}}"#,
            ),
            (
                "gemini",
                r#"{"cwd":"C:/work/wrong","messages":[{"type":"user","content":"opening"},
{"type":"gemini","content":{"parts":[{"functionCall":{"name":"read_file","args":{"paths":["C:/work/repo/src","D:/sdk workspace/lib.rs"]}}}]}}]}"#,
            ),
        ];
        for (source, data) in frames {
            let file = temp.path().join(format!(
                "{source}.{}",
                if source == "gemini" { "json" } else { "jsonl" }
            ));
            fs::write(&file, data).unwrap();
            let doc = Document {
                source,
                path: file,
                root: None,
                modified_ms: 0,
                claude_dir: None,
            };
            for root in &roots {
                assert!(
                    read_document(
                        &doc,
                        &AttributionRoots::new(vec![root.clone()], None),
                        &mut aliases::Cache::new(),
                        true,
                        |_, _, _| {}
                    ) == Some(true),
                    "{source} {root}"
                );
            }
            assert!(
                read_document(
                    &doc,
                    &AttributionRoots::new(vec!["c:/work/repo-other".into()], None),
                    &mut aliases::Cache::new(),
                    true,
                    |_, _, _| {}
                ) == Some(false),
                "{source}"
            );
        }
    }

    #[test]
    fn malformed_gemini_document_leaves_no_partial_search_or_session_result() {
        let temp = tempfile::tempdir().unwrap();
        let doc = Document {
            source: "gemini",
            path: temp.path().join("bad.json"),
            root: None,
            modified_ms: 0,
            claude_dir: None,
        };
        fs::write(
            &doc.path,
            r#"{"messages":[{"type":"user","content":"needle"}],"cwd":"C:/repo","broken":}"#,
        )
        .unwrap();
        let roots = AttributionRoots::new(vec!["c:/repo".to_owned()], None);
        assert!(
            detail(
                temp.path(),
                &doc,
                &roots,
                &mut aliases::Cache::new(),
                false,
                0..1,
                false
            )
            .is_none()
        );
        for project_only in [false, true] {
            let options = SearchOptions {
                current: false,
                source: Some("gemini"),
                limit: 10,
                project_only,
                exclude_sessions: &[],
                include_active: true,
                since: None,
                role: None,
                per_session: 1,
            };
            let query = parse_query("needle");
            let context = SearchContext {
                roots: &roots,
                query: &query,
                echo_terms: &["needle"],
                options: &options,
                since: None,
            };
            let mut corpus = Corpus::new(1);
            scan_one(&doc, 0, &context, &mut corpus, &mut aliases::Cache::new());
            assert!(corpus.hits.is_empty());
            assert_eq!((corpus.turns, corpus.length, corpus.df), (0, 0, vec![0]));
        }
    }

    #[test]
    fn attribution_ignores_outputs_echoes_and_path_prefix_lookalikes() {
        let doc = Document {
            source: "codex",
            path: PathBuf::from("fixture"),
            root: None,
            modified_ms: 0,
            claude_dir: None,
        };
        let roots = AttributionRoots::new(
            vec!["c:/work/repo".to_owned(), "d:/sdk workspace".to_owned()],
            None,
        );
        let mut ownership = Attribution::new(&roots, &doc);
        let mut cache = aliases::Cache::new();
        for line in [
            r#"{"type":"function_call_output","cwd":"C:/work/repo","output":{"path":"D:/sdk workspace"}}"#,
            r#"{"type":"tool","cwd":"C:/work/repo","state":{"output":{"root":"D:/sdk workspace"}}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call","name":"mcp__keel__keel_mem_search","arguments":{"cwd":"C:/work/repo","query":"D:/sdk workspace"}}}"#,
            r#"{"type":"function_call","name":"shell","arguments":{"cwd":"C:/work/repo","command":"keel --json -C 'D:/sdk workspace' mem search 'secret'"}}"#,
            r#"{"role":"assistant","content":[{"type":"tool_result","content":{"cwd":"C:/work/repo"}}]}"#,
            r#"{"role":"user","content":"I opened C:/work/repo and D:/sdk workspace"}"#,
            r#"{"type":"turn_context","payload":{"cwd":"C:/work/repo-other"}}"#,
        ] {
            ownership.observe_line(line, &mut cache);
            assert!(!ownership.any(), "{line}");
        }
        ownership.observe_line(
            r#"{"type":"tool_call","command":"read","input":{"cwd":"C:/Work/Repo/src"}}"#,
            &mut cache,
        );
        assert_eq!(ownership.remaining, 1);
        ownership.observe_line(
            r#"{"type":"TOOL_CALL","input":{"paths":["file:///D:/sdk%20workspace/src"]}}"#,
            &mut cache,
        );
        assert_eq!(ownership.remaining, 0);
    }

    #[test]
    fn linked_memory_reads_all_selected_repo_artifacts_and_preserves_origin() {
        let temp = tempfile::tempdir().unwrap();
        let roots: Vec<_> = ["a", "b", "c", "unrelated"]
            .into_iter()
            .map(|name| temp.path().join(name))
            .collect();
        for root in &roots {
            let notes = root.join(".keel/rules");
            fs::create_dir_all(&notes).unwrap();
            fs::write(root.join(".keel/config.yaml"), "version: 1").unwrap();
            fs::write(notes.join("same.md"), "linked marker documentation").unwrap();
        }
        let options = || SearchOptions {
            current: false,
            source: Some("keel"),
            limit: 20,
            project_only: true,
            exclude_sessions: &[],
            include_active: true,
            since: None,
            role: None,
            per_session: 1,
        };
        let hits = search_linked(&roots[0], &roots[..3], "marker", options()).unwrap();
        let sessions = sessions_linked(&roots[0], &roots[..3], Some("keel"), 20).unwrap();
        assert_eq!(hits.len(), 3);
        assert_eq!(sessions.len(), 3);
        for root in &roots[..3] {
            let file = display(&root.join(".keel/rules/same.md"));
            assert!(hits.iter().any(|hit| hit.file == file));
            assert!(sessions.iter().any(|session| session.file == file));
        }
        let local = search(&roots[0], "marker", options()).unwrap();
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].file, ".keel/rules/same.md");
    }

    #[test]
    fn search_echoes_are_filtered_without_losing_discussion_of_the_tool() {
        let terms = ["alpha", "beta"];
        for echo in [
            "$ keel mem search 'alpha beta' --limit 4",
            "keel_mem_search({\"query\":\"anything\"})",
            "I ran `keel mem search alpha beta -n 4` yesterday",
            "Shell input: `keel.exe mem search \"alpha  beta\"`",
            "I ran `keel mem search --scope project -n 5 'alpha beta'` yesterday",
            r#"Shell input: `keel mem search -C 'D:/repo' --scope project --limit=5 "alpha beta"`"#,
            "keel mem search --json --include-active alpha beta",
            r#"Ran `keel mem search --root="D:/repo with spaces" --source codex --exclude-session=active -- alpha beta`"#,
            r#"Tool input: {"name":"mcp__keel__keel_mem_search", "arguments":{"query":"Alpha\tBeta"}}"#,
        ] {
            assert!(search_echo(&echo.to_lowercase(), &terms), "{echo}");
        }
        for useful in [
            "Compared with grep, `keel mem search` finds alpha beta in older transcripts.",
            "The `keel_mem_search` response includes a score for alpha beta.",
            "`keel mem search` ranks alpha beta by coverage.",
            "keel mem search ranks alpha beta by coverage.",
            "`keel_mem_search` returns alpha beta from three sessions.",
            "I used `keel mem search 'other'` to investigate alpha beta.",
            "I Used `keel mem search --scope project 'other'` to investigate Alpha Beta.",
            "The `keel mem search --source` option helps narrow Alpha Beta results.",
        ] {
            assert!(!search_echo(&useful.to_lowercase(), &terms), "{useful}");
        }
        assert!(search_echo(
            "ran `keel mem search -- alpha -beta`",
            &["alpha", "-beta"]
        ));
    }

    #[test]
    fn top_k_uses_each_sessions_best_turn_even_across_overlapping_locations() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        fs::create_dir_all(root.join("notes/child")).unwrap();
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(
            root.join(".keel/config.yaml"),
            "memory: {sources: [notes, notes/child]}",
        )
        .unwrap();
        fs::write(
            root.join("notes/child/session.jsonl"),
            r#"{"role":"user","text":"alpha beta"}
{"role":"assistant","text":"alpha beta beta best"}
{"role":"assistant","text":"Logged `keel mem search 'alpha beta'` for alpha beta beta beta beta"}"#,
        )
        .unwrap();
        fs::write(root.join("notes/doc.md"), "alpha beta artifact").unwrap();
        let hits = search(
            root,
            "alpha beta",
            SearchOptions {
                current: false,
                source: Some("custom"),
                limit: 2,
                project_only: false,
                exclude_sessions: &[],
                include_active: true,
                since: None,
                role: None,
                per_session: 1,
            },
        )
        .unwrap();
        assert_eq!(hits.len(), 2);
        // BM25 length normalization prefers the compact matching turn here.
        assert_eq!(hits.iter().filter(|hit| hit.role != "artifact").count(), 1);
        assert!(hits.iter().any(|hit| hit.snippet == "alpha beta"));
        assert!(hits.iter().any(|hit| hit.role == "artifact"));
        assert!(
            hits.iter()
                .all(|hit| hit.score.is_finite() && hit.score > 5.0)
        );
    }

    #[test]
    fn snippet_preserves_unicode_and_collapses_whitespace() {
        let text = format!(
            "{}\t🚀  Two\nWORDS   {}",
            "甲".repeat(130),
            "乙".repeat(130)
        );
        let stats = analyze(&text, &parse_query("words two"));
        let snippet = snippet(&text, stats.center).render();
        assert!(snippet.starts_with("...甲"));
        assert!(snippet.contains("🚀 Two WORDS 乙"));
        assert!(snippet.ends_with("乙..."));
    }

    #[test]
    fn title_truncation_never_splits_a_unicode_scalar() {
        let text = format!("{}🚀tail", "甲".repeat(79));
        let title = title(&text, Path::new("note.md"));
        assert!(title.ends_with('🚀'));
        assert_eq!(title.chars().count(), 80);
    }

    #[test]
    fn quoted_phrases_and_fragment_cleanup() {
        let query = parse_query(r#""verify gate""#);
        assert_eq!(analyze("verify gate after success", &query).phrases, 1);
        assert_eq!(analyze("verify new gate", &query).phrases, 0);
        let clean = clean_text(r"\-\-\-  \*\*hello\*\* &#x20; &amp; &#27835; \ world");
        assert_eq!(clean, "--- **hello** & 治 world");
        assert_eq!(highlights("verify gate", &query), [[0, 11]]);
    }

    #[test]
    fn highlights_merge_overlaps_and_adjacent_ranges_in_cleaned_snippets() {
        let snippet = clean_text(r"🚀 先 &#x20; 超时验证 后");
        let spans = highlights(&snippet, &parse_query("超时验证"));
        assert_eq!(spans, [[4, 8]]);
        let [start, end] = spans[0];
        assert_eq!(
            snippet
                .chars()
                .skip(start)
                .take(end - start)
                .collect::<String>(),
            "超时验证"
        );
        assert_eq!(
            highlights("verifyGateTime", &parse_query("gate time")),
            [[6, 14]]
        );
        assert_eq!(
            highlights("alpha beta", &parse_query(r#"alpha "alpha beta""#)),
            [[0, 10]]
        );
    }

    #[test]
    fn quoted_highlights_project_lowercase_expansions_to_original_scalars() {
        let text = "İ🙂 中文 VERIFY GATE 后";
        let query = parse_query(r#""verify gate""#);
        let stats = analyze(text, &query);
        assert_eq!(stats.phrases, 1);
        assert_eq!(stats.center, text.find("VERIFY").unwrap());
        let spans = highlights(text, &query);
        assert_eq!(spans, [[6, 17]]);
        let [start, end] = spans[0];
        assert_eq!(
            text.chars()
                .skip(start)
                .take(end - start)
                .collect::<String>(),
            "VERIFY GATE"
        );

        let text = "前🚀 İ TEST 后";
        let query = parse_query("\"i\u{307} test\"");
        assert_eq!(analyze(text, &query).phrases, 1);
        assert_eq!(highlights(text, &query), [[3, 9]]);
        assert!(highlights("İ", &parse_query(r#""i""#)).is_empty());
    }

    #[test]
    fn search_filters_and_many_turns_are_deterministic() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("notes")).unwrap();
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(
            root.join(".keel/config.yaml"),
            "version: 1\nmemory:\n  sources: [notes]\n",
        )
        .unwrap();
        for doc in ["a", "b", "c"] {
            fs::write(
                root.join("notes").join(format!("{doc}.jsonl")),
                r#"{"role":"user","text":"needle user","timestamp":"2025-02-01T00:00:00Z"}
{"role":"assistant","text":"needle assistant","timestamp":"2025-02-02T00:00:00Z"}
{"role":"user","text":"needle old","timestamp":"2024-01-01T00:00:00Z"}
{"role":"user","text":"needle newer user","timestamp":"2025-02-03T00:00:00Z"}"#,
            )
            .unwrap();
        }
        let find = || {
            search(
                root,
                "needle",
                SearchOptions {
                    current: false,
                    source: Some("custom"),
                    limit: 10,
                    project_only: false,
                    exclude_sessions: &[],
                    include_active: true,
                    since: Some("2025-01-01"),
                    role: Some("user"),
                    per_session: 2,
                },
            )
            .unwrap()
        };
        let hits = find();
        assert_eq!(hits.len(), 6);
        assert!(
            hits.iter()
                .all(|hit| hit.role == "user" && !hit.snippet.ends_with("old"))
        );
        assert_eq!(
            serde_json::to_string(&hits).unwrap(),
            serde_json::to_string(&find()).unwrap()
        );
        assert_eq!(since_ms("2h", 8_000_000).unwrap(), 800_000);
        assert!(since_ms("invalid", 0).is_err());
    }

    #[test]
    fn turns_skip_bad_bytes_and_use_only_recognized_roles() {
        let temp = tempfile::tempdir().unwrap();
        let doc = Document {
            source: "codex",
            claude_dir: None,
            path: temp.path().join("session.jsonl"),
            root: None,
            modified_ms: 0,
        };
        let mut bytes = b"[]\nnot json\n{\"role\":\"user\",\"text\":\"\xff\"}\n".to_vec();
        bytes.extend_from_slice(
            br#"{"type":"assistant","message":{"role":"tool","text":"ignored"}}
{"created_at":"T","payload":{"role":"human","content":["one",{"text":"two"},{"content":"three"}]}}
{"type":"model","message":{},"content":" fallback "}"#,
        );
        fs::write(&doc.path, bytes).unwrap();
        let mut parsed = Vec::new();
        let _ = read_document(
            &doc,
            &AttributionRoots::new(vec!["/repo".into()], None),
            &mut aliases::Cache::new(),
            false,
            |role, text, timestamp| {
                parsed.push((role, text.to_owned(), timestamp.map(str::to_owned)))
            },
        );
        assert_eq!(
            parsed,
            [
                ("user", "one\ntwo\nthree".into(), Some("T".into())),
                ("assistant", "fallback".into(), None)
            ]
        );
    }
}

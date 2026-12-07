use crate::config;
use crate::paths::{ascii_slug, display, js_whitespace, relative, resolve, trim};
use anyhow::{Result, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{
    Deserialize, Serialize,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, value::RawValue};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashSet;
use std::env;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek};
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
        if let Some(value) = env::var_os("KEEL_MEM_DIRS") {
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
                modified_ms: DateTime::<Utc>::from(rounded).timestamp_millis(),
            })
        })
}

fn documents(root: &Path, source: Option<&str>) -> Result<impl Iterator<Item = Document> + use<>> {
    Ok(locations(root, source)?
        .into_iter()
        .flat_map(|(name, dir)| source_documents(name, dir)))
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
                .filter(|doc| detail(root, doc, false, 0).is_some())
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
    let value = decoded.replace('\\', "/").to_lowercase();
    let (prefix, rest) = if let Some(rest) = value.strip_prefix('/') {
        ("/", rest)
    } else if matches!(value.as_bytes(), [letter,b':',b'/',..] if letter.is_ascii_alphabetic()) {
        (&value[..2], &value[3..])
    } else {
        return None;
    };
    let mut parts = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let relative = parts.join("/");
    Some(if prefix == "/" || relative.is_empty() {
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

fn ownership(data: &Value, root: &str) -> Option<bool> {
    fn inspect(value: &Value, root: &str) -> Option<bool> {
        if let Some(text) = value.as_str() {
            let path = normalized_path(text)?;
            if path_matches_root(&path, root) {
                return Some(true);
            }
            if let Some(raw) = decode_raw_path(text)
                && let Some(canon) = canonical_normalized_path(Path::new(raw.as_ref()))
            {
                return Some(path_matches_root(&canon, root));
            }
            return Some(false);
        }
        let mut known = None;
        if let Some(items) = value.as_array() {
            for item in items {
                if let Some(owner) = inspect(item, root) {
                    known = Some(known.unwrap_or(false) || owner);
                }
            }
        } else if value.is_object() {
            for key in ["path", "uri", "root", "fsPath"] {
                if let Some(owner) = value[key].as_str().and_then(|_| inspect(&value[key], root)) {
                    known = Some(known.unwrap_or(false) || owner);
                }
            }
        }
        known
    }
    let mut known = None;
    for record in [data, &data["payload"], &data["metadata"]] {
        for key in [
            "cwd",
            "workspace",
            "workspacePath",
            "workspaceRoot",
            "workspaceUri",
            "workspaceFolders",
            "workspaces",
            "projectPath",
        ] {
            if let Some(owner) = inspect(&record[key], root) {
                known = Some(known.unwrap_or(false) || owner);
            }
        }
    }
    known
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

struct Chat<'a, F> {
    root: &'a str,
    message: F,
}

impl<'de, F: FnMut(&Value)> Visitor<'de> for Chat<'_, F> {
    type Value = Option<bool>;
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
                "cwd" | "workspace" | "workspacePath" | "workspaceRoot" | "workspaceUri"
                | "workspaceFolders" | "workspaces" | "projectPath" | "payload" | "metadata" => {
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
        Ok(ownership(&record, self.root))
    }
}

fn gemini_pass(
    reader: &mut impl BufRead,
    root: &str,
    message: impl FnMut(&Value),
) -> serde_json::Result<Option<bool>> {
    let mut parser = serde_json::Deserializer::from_reader(reader);
    let owner = de::Deserializer::deserialize_map(&mut parser, Chat { root, message })?;
    parser.end()?;
    Ok(owner)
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

fn visit_document(
    doc: &Document,
    root: &str,
    full_artifact: bool,
    mut visit: impl FnMut(&'static str, &str, Option<&str>, bool),
) {
    let intrinsic = matches!(doc.source, "keel" | "custom");
    let Ok(mut file) = File::open(&doc.path) else {
        return;
    };
    if doc.path.extension().is_some_and(|ext| ext == "md") {
        if let Ok(Some(text)) = artifact_preview(&mut file, full_artifact) {
            visit("artifact", trim(&text), None, intrinsic);
        }
        return;
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if doc.source == "gemini" {
        let mut first_owner = None;
        let Ok(owner) = gemini_pass(&mut reader, root, |msg| {
            if first_owner.is_none() {
                first_owner = ownership(msg, root);
            }
        }) else {
            return;
        };
        if reader.rewind().is_err() {
            return;
        }
        let project = owner.or(first_owner).unwrap_or(false);
        let _ = gemini_pass(&mut reader, root, |msg| {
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
                    project,
                );
            }
        });
        return;
    }
    let mut line = Vec::new();
    let mut project = None;
    if matches!(doc.source, "claude" | "codex" | "antigravity") {
        let inspect_lines = if doc.source == "antigravity" {
            usize::MAX
        } else {
            32
        };
        for _ in 0..inspect_lines {
            line.clear();
            if !matches!(reader.read_until(b'\n', &mut line), Ok(size) if size > 0) {
                break;
            }
            if let Ok(text) = std::str::from_utf8(&line)
                && let Ok(data) = serde_json::from_str::<Value>(trim(text))
            {
                project = ownership(&data, root);
            }
            if project.is_some() {
                break;
            }
        }
        if reader.rewind().is_err() {
            return;
        }
    }
    let project = project.unwrap_or_else(|| {
        intrinsic
            || doc.claude_dir.as_ref().is_some_and(|name| {
                let encoded: String = root
                    .encode_utf16()
                    .map(|unit| {
                        char::from_u32(u32::from(unit))
                            .filter(char::is_ascii_alphanumeric)
                            .unwrap_or('-')
                    })
                    .collect();
                *name == encoded
                    || (root.as_bytes().get(1) == Some(&b':')
                        && *name == format!("{}{}", &encoded[..1], &encoded[2..]))
            })
    });
    let mut emit = |role, text: &str, stamp: Option<&str>| visit(role, text, stamp, project);
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(text) = std::str::from_utf8(&line) {
                    json_turn(doc.source, trim(text), &mut emit);
                }
            }
        }
    }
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
}

fn detail(root: &Path, doc: &Document, project_only: bool, turn_limit: usize) -> Option<Detail> {
    let mut turns = Vec::new();
    let mut count = 0;
    let mut first_user = false;
    let mut name = String::new();
    visit_document(
        doc,
        &canonical_normalized_path(root).unwrap_or_default(),
        turn_limit > 0,
        |role, text, stamp, project| {
            if project_only && !project {
                return;
            }
            if turns.len() < turn_limit {
                turns.push(Turn {
                    role,
                    text: text.to_owned(),
                    timestamp: stamp.map(str::to_owned),
                });
            }
            if count == 0 || (role == "user" && !first_user) {
                name = title(text, &doc.path);
                first_user = role == "user";
            }
            count += 1;
        },
    );
    (count != 0).then(|| Detail {
        turns,
        summary: Session {
            id: doc.id(),
            source: doc.source,
            file: doc.file(root),
            title: name,
            updated_at: DateTime::from_timestamp_millis(doc.modified_ms)
                .unwrap_or(DateTime::UNIX_EPOCH)
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            turn_count: count,
        },
    })
}

pub(crate) fn sessions(
    root: &Path,
    source: Option<&str>,
    limit: usize,
    project: bool,
) -> Result<Vec<Session>> {
    validate_source(source)?;
    let mut best: Vec<(i64, Session)> = Vec::new();
    if limit == 0 {
        return Ok(Vec::new());
    }
    for doc in documents(root, source)? {
        if best.len() == limit
            && best
                .last()
                .is_some_and(|(modified, _)| doc.modified_ms < *modified)
        {
            continue;
        }
        if let Some(Detail { summary, .. }) = detail(root, &doc, project, 0) {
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

pub(crate) fn show(root: &Path, id: &str, limit: usize) -> Result<Detail> {
    let mut found = None;
    let mut ambiguous = false;
    for doc in documents(root, None)? {
        let key = doc.id();
        if key.ends_with(id)
            && let Some(result) = detail(root, &doc, false, limit)
        {
            if key == id {
                return Ok(result);
            }
            ambiguous |= found.is_some();
            found = Some(result);
        }
    }
    if ambiguous {
        bail!("Ambiguous memory session ID: {id}")
    }
    found.ok_or_else(|| anyhow::anyhow!("Memory session not found: {id}"))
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
    session_id: String,
    source: &'static str,
    file: String,
    role: &'static str,
    score: f64,
    matches: Vec<[usize; 2]>,
    snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp: Option<String>,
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
    normalized_root: &'a str,
    query: &'a Query,
    echo_terms: &'a [&'a str],
    options: &'a SearchOptions<'a>,
    since: Option<i64>,
}

fn scan_one(doc: &Document, order: usize, context: &SearchContext<'_>, corpus: &mut Corpus) {
    let mut turn = 0;
    visit_document(
        doc,
        context.normalized_root,
        true,
        |role, text, timestamp, project| {
            turn += 1;
            if (context.options.project_only && !project)
                || context.options.role.is_some_and(|filter| filter != role)
            {
                return;
            }
            let effective_ms = || timestamp.and_then(date_ms).unwrap_or(doc.modified_ms);
            if context
                .since
                .is_some_and(|threshold| effective_ms() < threshold)
                || (text
                    .as_bytes()
                    .windows(4)
                    .any(|bytes| bytes.eq_ignore_ascii_case(b"keel"))
                    && search_echo(&text.to_lowercase(), context.echo_terms))
            {
                return;
            }
            let relevance = analyze(text, context.query);
            corpus.turns += 1;
            corpus.length += relevance.length;
            for (seen, &count) in corpus.df.iter_mut().zip(&relevance.counts) {
                *seen += usize::from(count != 0);
            }
            if relevance.counts.iter().all(|&count| count == 0) {
                return;
            }
            let snippet = snippet(text, relevance.center);
            corpus.hits.push(Candidate {
                role,
                relevance,
                snippet,
                timestamp: timestamp.map(str::to_owned),
                effective_ms: effective_ms(),
                project,
                document: order,
                turn,
            });
        },
    );
}

pub(crate) fn search(root: &Path, query: &str, options: SearchOptions<'_>) -> Result<Vec<Hit>> {
    validate_source(options.source)?;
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
    let normalized = canonical_normalized_path(root).unwrap_or_default();
    let mut seen_documents = HashSet::new();
    let documents: Vec<_> = documents(root, options.source)?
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
        normalized_root: &normalized,
        query: &parsed_query,
        echo_terms: &echo_terms,
        options: &options,
        since,
    };
    let mut corpus = Corpus::new(term_count);
    let scan = || {
        let mut output = Corpus::new(term_count);
        loop {
            let order = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(doc) = documents.get(order) else {
                break;
            };
            scan_one(doc, order, &context, &mut output);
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
                session_id: id,
                source: doc.source,
                file: doc.file(root),
                role: hit.role,
                score: f64::from(score) / 1000.0,
                matches: highlights(&snippet, &parsed_query),
                snippet,
                timestamp: hit.timestamp,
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
                &serde_json::json!({"workspaceFolders":[{"uri":"file:///somewhere"},{"uri":"file:///Work/Repo"}]}),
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
        visit_document(&doc, "/repo", false, |role, text, timestamp, _| {
            parsed.push((role, text.to_owned(), timestamp.map(str::to_owned)))
        });
        assert_eq!(
            parsed,
            [
                ("user", "one\ntwo\nthree".into(), Some("T".into())),
                ("assistant", "fallback".into(), None)
            ]
        );
    }
}

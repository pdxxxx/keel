use crate::config::glob_paths;
use crate::paths::{ascii_slug, js_whitespace, posix, read_text, relative, trim};
use crate::{git, linked, paths, repos};
use anyhow::{Result, bail};
use regex::Regex;
use serde::Serialize;
use serde_json::{Value as JsonValue, json};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;
use yaml_serde::Value;

#[derive(Serialize)]
pub(crate) struct Rule {
    pub id: String,
    file: String,
    summary: String,
    pub severity: &'static str,
    pub paths: Vec<String>,
    global: bool,
    #[serde(flatten)]
    pub lifecycle: Lifecycle,
    #[serde(rename = "scopeError", skip_serializing_if = "Option::is_none")]
    invalid_scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lifecycle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub verified_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reviewed_at: Option<String>,
}

fn lifecycle(data: &Value) -> Lifecycle {
    Lifecycle {
        status: field(data, "status").map(str::to_owned),
        superseded_by: field(data, "supersededBy").map(str::to_owned),
        verified_by: data["verifiedBy"]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|v| trim(v).to_owned())
            .collect(),
        reviewed_at: field(data, "reviewedAt").map(str::to_owned),
    }
}

pub(crate) fn knowledge(text: &str) -> JsonValue {
    let Some((Ok(data), _)) = frontmatter(text) else {
        return json!({"kind":"reference"});
    };
    if scope_error(&data).is_some()
        || field(&data, "id").is_none()
        || field(&data, "summary").is_none()
        || (data.get("severity").is_some() && field(&data, "severity").and_then(severity).is_none())
    {
        return json!({"kind":"rule","status":"invalid"});
    }
    let mut result = json!(lifecycle(&data));
    result["kind"] = json!(field(&data, "severity").unwrap_or("guideline"));
    result["id"] = json!(field(&data, "id"));
    result["status"] = json!(field(&data, "status").unwrap_or("active"));
    result
}

fn scope_error(data: &Value) -> Option<String> {
    let Some(map) = data.as_mapping() else {
        return Some("Expected YAML frontmatter mapping".into());
    };
    for key in map.keys() {
        let key = key.as_str().unwrap_or("<non-string>");
        if !matches!(
            key,
            "id" | "summary"
                | "severity"
                | "paths"
                | "status"
                | "supersededBy"
                | "verifiedBy"
                | "reviewedAt"
        ) {
            return Some(format!("Unknown rule field `{key}`"));
        }
    }
    for key in ["paths", "verifiedBy"] {
        if data.get(key).is_some_and(|v| {
            !v.as_sequence().is_some_and(|items| {
                items
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| !trim(s).is_empty()))
            })
        }) {
            return Some(if key == "paths" {
                "`paths` must be an array of glob strings.".into()
            } else {
                format!("`{key}` must be an array of non-empty strings.")
            });
        }
    }
    if data.get("status").is_some()
        && !matches!(field(data, "status"), Some("active" | "superseded"))
    {
        return Some("Expected status active or superseded".into());
    }
    if data.get("supersededBy").is_some() != (field(data, "status") == Some("superseded"))
        || (data.get("supersededBy").is_some() && field(data, "supersededBy").is_none())
    {
        return Some("Only superseded rules must name a replacement in supersededBy".into());
    }
    None
}

#[derive(Serialize)]
pub(crate) struct Issue {
    pub file: String,
    pub message: String,
}

#[derive(Serialize)]
pub(crate) struct Validation {
    pub valid: bool,
    checked: usize,
    pub issues: Vec<Issue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<Issue>>,
}

pub(crate) struct MatchOptions<'a> {
    pub include_global: bool,
    pub include_body: bool,
    pub pinned: bool,
    pub best_effort_git: bool,
    pub linked: linked::Options<'a>,
}

impl Default for MatchOptions<'_> {
    fn default() -> Self {
        Self {
            include_global: true,
            include_body: false,
            pinned: false,
            best_effort_git: false,
            linked: linked::Options::default(),
        }
    }
}

#[cfg(test)]
fn match_across(
    fallback: &paths::RootSelection,
    targets: &[String],
    git_mode: Option<git::Changes<'_>>,
    include_global: bool,
    pinned: bool,
    options: linked::Options<'_>,
) -> Result<JsonValue> {
    match_across_with(
        fallback,
        targets,
        git_mode,
        MatchOptions { include_global, pinned, linked: options, ..Default::default() },
    )
}

// CLI, MCP and context share the same path attribution and repository selection.
pub(crate) fn match_across_with(
    fallback: &paths::RootSelection,
    targets: &[String],
    git_mode: Option<git::Changes<'_>>,
    options: MatchOptions<'_>,
) -> Result<JsonValue> {
    let MatchOptions {
        include_global,
        include_body,
        pinned,
        best_effort_git,
        linked: options,
    } = options;
    let mut groups = if targets.is_empty() {
        Vec::new()
    } else {
        repos::group_rule_paths(targets, &fallback.path, pinned, options.locked_root)?
    };
    if options.requested() && git_mode.is_none() && !best_effort_git {
        bail!("Linked rule matching requires Git changes; pass --git, --staged or --base");
    }
    let selected = if options.requested() {
        let selected = options.resolve(&fallback.path)?;
        // Git-only mode follows resolver order; explicit paths keep their inferred order.
        for repo in &selected.targets {
            if !groups.iter().any(|group| group.root == repo.root) {
                groups.push(repos::RulePathGroup {
                    root: repo.root.clone(),
                    paths: Vec::new(),
                });
            }
        }
        Some(selected)
    } else {
        None
    };
    if groups.is_empty() {
        groups.push(repos::RulePathGroup {
            root: fallback.path.clone(),
            paths: Vec::new(),
        });
    }
    let mut projects = Vec::new();
    for group in groups {
        let mut targets: BTreeSet<_> = group.paths.into_iter().collect();
        if let Some(mode) = git_mode {
            match git::changed_files(&group.root, mode) {
                Ok(changes) => targets.extend(changes),
                Err(error) if best_effort_git && error.is::<git::NoWorktree>() => {}
                Err(error) => return Err(error),
            }
        }
        let targets: Vec<_> = targets.into_iter().collect();
        let matched = if include_body {
            matching_with_body(&group.root, &targets, include_global, true)?
        } else {
            matching(&group.root, &targets, include_global)?
        };
        projects.push(json!({
            "root": paths::display(&group.root),
            "rootFallback": fallback.fallback && group.root == fallback.path,
            "targets": targets,
            "matched": matched,
        }));
    }
    let mut value = if projects.len() == 1 {
        projects.pop().expect("one resolved project")
    } else {
        json!({ "projects": projects })
    };
    if let Some(selected) = selected {
        linked::note_skips(&mut value, &selected);
    }
    Ok(value)
}

fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if dir.try_exists()? {
        for entry in WalkDir::new(dir) {
            let entry = entry?;
            if entry.file_type().is_file() && entry.file_name().to_string_lossy().ends_with(".md") {
                files.push(entry.into_path());
            }
        }
    }
    files.sort_by(|left, right| {
        left.to_string_lossy()
            .encode_utf16()
            .cmp(right.to_string_lossy().encode_utf16())
    });
    Ok(files)
}

pub(crate) fn frontmatter(text: &str) -> Option<(Result<Value, yaml_serde::Error>, &str)> {
    let rest = text
        .strip_prefix("---\r\n")
        .or_else(|| text.strip_prefix("---\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if matches!(line, "---\n" | "---\r\n" | "---") {
            let header = &rest[..offset];
            let header = header
                .strip_suffix("\r\n")
                .or_else(|| header.strip_suffix('\n'))
                .unwrap_or(header);
            return Some((yaml_serde::from_str(header), &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn field<'data>(data: &'data Value, key: &str) -> Option<&'data str> {
    data[key]
        .as_str()
        .map(trim)
        .filter(|value| !value.is_empty())
}

fn severity(value: &str) -> Option<&'static str> {
    match value {
        "invariant" => Some("invariant"),
        "guideline" => Some("guideline"),
        "adr" => Some("adr"),
        _ => None,
    }
}

pub(crate) fn list(root: &Path) -> Result<Vec<Rule>> {
    list_with_body(root, false)
}

fn list_with_body(root: &Path, include_body: bool) -> Result<Vec<Rule>> {
    let dir = root.join(".keel/rules");
    let mut rules = Vec::new();
    for path in files(&dir)? {
        let name = relative(&dir, &path);
        let text = read_text(&path)?;
        let (data, body) = frontmatter(&text)
            .map(|(parsed, body)| (parsed.unwrap_or(Value::Null), body))
            .unwrap_or((Value::Null, &text));
        if name == "index.md" && data["id"].as_str().is_none() {
            continue;
        }
        let paths = glob_paths(&data["paths"]);
        let invalid_scope = scope_error(&data);
        rules.push(Rule {
            id: field(&data, "id").map_or_else(
                || name.strip_suffix(".md").unwrap_or(&name).replace('/', ":"),
                str::to_owned,
            ),
            file: relative(root, &path),
            summary: field(&data, "summary")
                .unwrap_or_else(|| {
                    body.lines()
                        .map(trim)
                        .find(|line| !line.is_empty())
                        .unwrap_or("")
                        .trim_start_matches('#')
                        .trim_start_matches(js_whitespace)
                })
                .to_owned(),
            severity: field(&data, "severity")
                .and_then(severity)
                .unwrap_or("guideline"),
            global: paths.is_empty() && invalid_scope.is_none(),
            lifecycle: lifecycle(&data),
            invalid_scope,
            paths,
            body: include_body.then(|| trim(body).to_owned()),
        });
    }
    Ok(rules)
}

pub(crate) fn show(root: &Path, id: &str) -> Result<Rule> {
    let mut rules = list_with_body(root, true)?.into_iter().filter(|rule| rule.id == id);
    let rule = rules.next().ok_or_else(|| anyhow::anyhow!("Rule not found: {id}"))?;
    if rules.next().is_some() {
        bail!("Rule ID is ambiguous: {id}");
    }
    Ok(rule)
}

pub(crate) fn add(
    root: &Path,
    id: &str,
    summary: &str,
    level: Option<&str>,
    paths: &[&str],
    body: Option<&str>,
    force: bool,
) -> Result<Rule> {
    let clean = ascii_slug(trim(id), "_-");
    let id = clean.trim_matches('-');
    if id.is_empty() {
        bail!("Rule id must contain alphanumeric characters.");
    }
    if id.eq_ignore_ascii_case("index") {
        bail!("Rule id index is reserved for the managed template");
    }
    if paths.iter().any(|path| trim(path).is_empty()) {
        bail!("Rule paths must be non-empty strings");
    }
    let severity = severity(level.unwrap_or("invariant"))
        .ok_or_else(|| anyhow::anyhow!("Invalid severity: expected invariant, guideline or adr"))?;
    let paths: Vec<_> = paths
        .iter()
        .map(|path| trim(path))
        .filter(|path| !path.is_empty())
        .map(posix)
        .collect();
    let summary = trim(summary);
    anyhow::ensure!(!summary.is_empty(), "Rule summary cannot be empty.");
    let file = format!(".keel/rules/{id}.md");
    let dest = root.join(&file);
    crate::paths::check_write(root, &dest)?;
    if dest.exists() && !force {
        bail!("Rule file already exists: {file}");
    }
    let mut header = format!(
        "id: {}\nsummary: {}\nseverity: {severity}",
        serde_json::to_string(id)?,
        serde_json::to_string(summary)?
    );
    if !paths.is_empty() {
        header.push_str("\npaths:");
        for pattern in &paths {
            header.push_str(&format!("\n  - {}", serde_json::to_string(pattern)?));
        }
    }
    let body = body.map(trim).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| format!("# {id}\n\n## Why\n\nExplain the non-obvious invariant, tradeoff, or failure mode this prevents.\n"));
    std::fs::create_dir_all(root.join(".keel/rules"))?;
    crate::paths::write_bytes(
        &dest,
        format!("---\n{header}\n---\n\n{body}\n").as_bytes(),
        force && dest.try_exists()?,
    )?;
    Ok(Rule {
        id: id.to_owned(),
        file,
        summary: summary.to_owned(),
        severity,
        global: paths.is_empty(),
        lifecycle: Lifecycle::default(),
        invalid_scope: None,
        paths,
        body: None,
    })
}

fn glob_units(text: &str) -> Cow<'_, str> {
    if text.chars().all(|character| character.len_utf16() == 1) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.encode_utf16()
            .map(|unit| {
                char::from_u32(u32::from(unit))
                    .unwrap_or_else(|| char::from_u32(0xf0000 + u32::from(unit - 0xd800)).unwrap())
            })
            .collect(),
    )
}

fn compile_glob(pattern: &str) -> Result<Regex> {
    let normalized = posix(pattern);
    let units = glob_units(normalized.trim_start_matches('/'));
    let mut chars = units.chars().peekable();
    let mut expression = String::from(r"\A");
    while let Some(character) = chars.next() {
        match character {
            '*' if chars.next_if_eq(&'*').is_some() => {
                if chars.next_if_eq(&'/').is_some() {
                    expression.push_str(r"(?:[^\r\n\x{2028}\x{2029}]*/)?");
                } else {
                    expression.push_str(r"[^\r\n\x{2028}\x{2029}]*");
                }
            }
            '*' => expression.push_str("[^/]*"),
            '?' => expression.push_str("[^/]"),
            literal => expression.push_str(&regex::escape(literal.encode_utf8(&mut [0; 4]))),
        }
    }
    expression.push_str(r"\z");
    Ok(Regex::new(&expression)?)
}

pub(crate) fn matches_paths(patterns: &[String], targets: &[String]) -> Result<bool> {
    for pattern in patterns {
        let matcher = compile_glob(pattern)?;
        if targets
            .iter()
            .any(|target| matcher.is_match(&glob_units(target.trim_start_matches('/'))))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn matching_files(patterns: &[String], targets: &[String]) -> Result<Vec<String>> {
    let matchers = patterns
        .iter()
        .map(|p| compile_glob(p))
        .collect::<Result<Vec<_>>>()?;
    Ok(targets
        .iter()
        .filter(|path| {
            let units = glob_units(path.trim_start_matches('/'));
            matchers.iter().any(|m| m.is_match(&units))
        })
        .cloned()
        .collect())
}

pub(crate) fn matching(root: &Path, targets: &[String], include_global: bool) -> Result<Vec<Rule>> {
    matching_with_body(root, targets, include_global, false)
}

pub(crate) fn matching_with_body(
    root: &Path,
    targets: &[String],
    include_global: bool,
    include_body: bool,
) -> Result<Vec<Rule>> {
    let targets: Vec<_> = targets.iter().map(|target| posix(&posix(target))).collect();
    let mut matched = Vec::new();
    for rule in list_with_body(root, include_body)? {
        if let Some(reason) = &rule.invalid_scope {
            bail!("{}: {reason}", rule.file);
        }
        if rule.lifecycle.status.as_deref() == Some("superseded") {
            continue;
        }
        if rule.global {
            if include_global {
                matched.push(rule);
            }
        } else if !targets.is_empty() && matches_paths(&rule.paths, &targets)? {
            matched.push(rule);
        }
    }
    Ok(matched)
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Sequence(items) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_string(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Mapping(_) => "[object Object]".into(),
        Value::Tagged(tagged) => js_string(&tagged.value),
    }
}

pub(crate) fn working_files(root: &Path) -> Result<Vec<String>> {
    let mut targets = Vec::new();
    for entry in WalkDir::new(root).into_iter().filter_entry(|entry| {
        let name = entry.file_name().to_str();
        entry.depth() == 0
            || (name != Some(".git")
                && !(entry.file_type().is_dir()
                    && matches!(name, Some("node_modules" | "target" | "dist"))))
    }) {
        let entry = entry?;
        if entry.file_type().is_file() {
            targets.push(relative(root, entry.path()));
        }
    }
    Ok(targets)
}

pub(crate) fn check(root: &Path, stale: bool) -> Result<Validation> {
    let dir = root.join(".keel/rules");
    let mut issues = Vec::new();
    let mut checked = 0;
    let mut seen = HashMap::new();
    let mut warnings = Vec::new();
    let mut targets = None;
    let mut global_count = 0;
    let mut replacements = Vec::new();
    let mut active = std::collections::HashSet::new();
    let mut bodies = HashMap::new();
    let mut gates = None;
    for path in files(&dir)? {
        let text = read_text(&path)?;
        let parsed = frontmatter(&text);
        if relative(&dir, &path) == "index.md" && parsed.is_none() {
            continue;
        }
        checked += 1;
        let file = relative(root, &path);
        if stale
            && let Some((Ok(data), body)) = &parsed
            && field(data, "status") != Some("superseded")
        {
            let body = trim(body);
            let mut warn = |message| {
                warnings.push(Issue {
                    file: file.clone(),
                    message,
                })
            };
            if body.is_empty()
                || body.ends_with(
                    "Explain the non-obvious invariant, tradeoff, or failure mode this prevents.",
                )
            {
                warn("Add the reason for this rule; its body is blank or still a template.".into());
            } else if let Some(other) = bodies.insert(body.to_owned(), file.clone()) {
                warn(format!(
                    "Same rule body as {other}; review for duplication."
                ));
            }
            if let Some(date) = field(data, "reviewedAt")
                && let Ok(day) = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                && (chrono::Utc::now().date_naive() - day).num_days() > 365
            {
                warn(format!(
                    "Last reviewed {date}; confirm this rule is still current."
                ));
            }
            if relative(&dir, &path) != "index.md" || data["id"].as_str().is_some() {
                let lines = text.lines().count();
                if lines > 80 {
                    warnings.push(Issue {
                        file: file.clone(),
                        message: format!("Rule has {lines} lines (recommended maximum: 80)."),
                    });
                }
                let patterns = glob_paths(&data["paths"]);
                if patterns.is_empty() {
                    global_count += 1;
                }
                for pattern in &patterns {
                    if targets.is_none() {
                        targets = Some(working_files(root)?);
                    }
                    if !matches_paths(
                        std::slice::from_ref(pattern),
                        targets.as_deref().unwrap_or_default(),
                    )? {
                        warnings.push(Issue {
                            file: file.clone(),
                            message: format!("Path glob `{pattern}` matches no repository files."),
                        });
                    }
                }
            }
        }
        let mut issue = |message| {
            issues.push(Issue {
                file: file.clone(),
                message,
            })
        };
        let data = match parsed {
            None => {
                issue("Missing YAML frontmatter (expected id, summary, severity).".into());
                continue;
            }
            Some((Err(error), _)) => {
                issue(format!("Invalid YAML frontmatter: {error}"));
                continue;
            }
            Some((Ok(data), _)) => data,
        };
        match field(&data, "id") {
            None => issue("Missing non-empty `id`.".into()),
            Some(id) => {
                if let Some(first) = seen.get(id) {
                    issue(format!(
                        "Duplicate rule id `{id}` (already defined in {first})."
                    ));
                } else {
                    seen.insert(id.to_owned(), file.clone());
                }
            }
        }
        if field(&data, "summary").is_none() {
            issue("Missing non-empty `summary`.".into());
        }
        if let Some(value) = data.get("severity")
            && value.as_str().map(trim).and_then(severity).is_none()
        {
            issue(format!(
                "Invalid severity `{}` (expected invariant | guideline | adr).",
                js_string(value)
            ));
        }
        if let Some(reason) = scope_error(&data) {
            issue(reason);
        }
        let meta = lifecycle(&data);
        if data.get("reviewedAt").is_some()
            && !meta
                .reviewed_at
                .as_deref()
                .is_some_and(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
        {
            issue("Expected reviewedAt in YYYY-MM-DD format".into());
        }
        if let Some(replacement) = meta.superseded_by {
            replacements.push((file.clone(), replacement));
        } else if let Some(id) = field(&data, "id") {
            active.insert(id.to_owned());
            for name in meta.verified_by {
                if gates.is_none() {
                    gates = Some(crate::config::load(root)?.gates);
                }
                if !gates.as_ref().unwrap().iter().any(|gate| gate.name == name) {
                    issue(format!("Unknown verifiedBy gate: {name}"));
                }
            }
        }
    }
    for (file, id) in replacements {
        if !active.contains(&id) {
            issues.push(Issue {
                file,
                message: format!("supersededBy must reference an active rule: {id}"),
            });
        }
    }
    if global_count > 5 {
        warnings.push(Issue {
            file: ".keel/rules".into(),
            message: format!("{global_count} global rules (recommended maximum: 5)."),
        });
    }
    Ok(Validation {
        valid: issues.is_empty(),
        checked,
        issues,
        warnings: stale.then_some(warnings),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn body_is_opt_in_and_show_uses_exact_ids() {
        let repo = tempfile::tempdir().unwrap();
        let path = repo.path();
        let rule = add(path, "auth-policy", "Authorize once", None, &[], Some("\n## Why\n\nCheck once.\n"), false).unwrap();
        assert!(serde_json::to_value(rule).unwrap().get("body").is_none());
        let selected = crate::paths::RootSelection { path: path.to_owned(), fallback: false };
        let without = match_across(&selected, &[], None, true, false, linked::Options::default()).unwrap();
        assert!(without["matched"][0].get("body").is_none());
        let with = match_across_with(&selected, &[], None, MatchOptions {include_body:true,..Default::default()}).unwrap();
        assert_eq!(with["matched"][0]["body"], "## Why\n\nCheck once.");
        assert_eq!(serde_json::to_value(show(path, "auth-policy").unwrap()).unwrap(), with["matched"][0]);
        assert!(show(path, "auth").is_err());
    }

    #[test]
    fn context_groups_include_bodies_even_without_git_changes() {
        let parent = tempfile::tempdir().unwrap();
        let base = parent.path().join("base");
        let peer = parent.path().join("peer");
        for (root, id, body) in [(&base, "base-policy", "Base body"), (&peer, "peer-policy", "Peer body")] {
            std::fs::create_dir_all(root.join(".keel")).unwrap();
            std::fs::write(root.join(".keel/config.yaml"), "version: 1\n").unwrap();
            add(root, id, id, None, &[], Some(body), false).unwrap();
        }
        let selected = crate::paths::RootSelection { path: paths::canonicalize(&base).unwrap(), fallback: false };
        let explicit = vec![peer.to_string_lossy().into_owned()];
        let linked = linked::Options { explicit: &explicit, ..Default::default() };
        assert!(match_across(&selected, &[], None, true, false, linked).is_err());
        let result = match_across_with(&selected, &[], None, MatchOptions {
            include_body: true, best_effort_git: true, linked, ..Default::default()
        }).unwrap();
        assert_eq!(result["projects"][0]["matched"][0]["body"], "Base body");
        assert_eq!(result["projects"][1]["matched"][0]["body"], "Peer body");
        assert_eq!(result["projects"][0]["targets"], json!([]));
    }

    #[test]
    fn stale_check_excludes_build_trees_and_keeps_warnings_separate_from_validity() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        for dir in [
            ".keel/rules",
            "src",
            "nested/target",
            "nested/node_modules",
            "dist",
            ".git",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            if dir != ".keel/rules" && dir != "src" {
                fs::write(root.join(dir).join("generated"), "").unwrap();
            }
        }
        fs::write(root.join("src/文.rs"), "").unwrap();
        fs::write(
            root.join(".keel/rules/a.md"),
            "---\nid: a\nsummary: scoped\npaths: [src/?.rs, '**/generated']\n---\nScoped reason",
        )
        .unwrap();
        for index in 0..6 {
            let body = if index == 0 {
                "line\r\n".repeat(77)
            } else {
                format!("Global reason {index}")
            };
            fs::write(
                root.join(format!(".keel/rules/g{index}.md")),
                format!("---\nid: g{index}\nsummary: Global\n---\n{body}"),
            )
            .unwrap();
        }
        assert!(check(root, false).unwrap().warnings.is_none());
        let report = check(root, true).unwrap();
        assert!(report.valid);
        let warnings = report.warnings.unwrap();
        assert_eq!(warnings.len(), 3);
        assert_eq!(
            warnings[0].message,
            "Path glob `**/generated` matches no repository files."
        );
        assert_eq!(
            warnings[1].message,
            "Rule has 81 lines (recommended maximum: 80)."
        );
        assert_eq!(
            warnings[2].message,
            "6 global rules (recommended maximum: 5)."
        );
    }

    #[test]
    fn frontmatter_closes_only_on_a_standalone_delimiter() {
        let header = [
            "---",
            "id: boundary",
            "---foo: harmless",
            "summary: |-",
            "  before",
            "  ---foo",
            "  after",
            "severity: adr",
            "---",
        ];
        for (newline, after, expected_body) in [
            ("\n", "\n# Body", "# Body"),
            ("\r\n", "\r\n# Body", "# Body"),
            ("\n", "", ""),
        ] {
            let rule = header.join(newline) + after;
            let (parsed, body) = frontmatter(&rule).unwrap();
            let data = parsed.unwrap();
            assert_eq!(data["---foo"].as_str(), Some("harmless"));
            assert_eq!(data["summary"].as_str(), Some("before\n---foo\nafter"));
            assert_eq!(data["severity"].as_str(), Some("adr"));
            assert_eq!(body, expected_body);
        }
        for closing in ["---foo", "--- \n", "---\r", "---\r# Body", "  ---\n"] {
            assert!(frontmatter(&format!("---\nid: boundary\nsummary: kept\n{closing}")).is_none());
        }
        let (parsed, body) = frontmatter("---\r\n---\r\n# Body").unwrap();
        assert!(parsed.unwrap().is_null());
        assert_eq!(body, "# Body");
    }

    #[test]
    fn glob_implements_keel_wildcards_not_shell_expansions() {
        for (pattern, path, expected) in [
            ("/src/**/a?.rs", "src/ab.rs", true),
            (r".\src\**\a?.rs", "src/nested/ab.rs", true),
            ("src/*", "src/sub/file", false),
            ("a**b", "a/sub/b", true),
            ("{a,b}[x]", "{a,b}[x]", true),
            ("{a,b}[x]", "ax", false),
            ("*", "line\nbreak", true),
            ("**", "line\nbreak", false),
            ("?", "界", true),
            ("?", "🚀", false),
            ("??", "🚀", true),
            ("🚀", "🚀", true),
        ] {
            assert_eq!(
                compile_glob(pattern).unwrap().is_match(&glob_units(path)),
                expected,
                "{pattern} {path}"
            );
        }
    }

    #[test]
    fn listing_falls_back_but_check_reports_each_problem() {
        let repo = tempfile::tempdir().unwrap();
        let dir = repo.path().join(".keel/rules");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("index.md"), "# Index").unwrap();
        fs::write(
            dir.join("a.md"),
            "---\r\nid: same\r\nsummary: First\r\n---\r\n",
        )
        .unwrap();
        fs::write(
            dir.join("b.md"),
            "---\nid: ' same '\nseverity: null\npaths: invalid\n---\n# Heading",
        )
        .unwrap();
        fs::write(dir.join("sub/c.md"), "\n## Legacy\n").unwrap();
        fs::write(dir.join("sub/d.md"), "---\nid: [bad\n---\n# Fallback").unwrap();
        let rules = list(repo.path()).unwrap();
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[1].summary, "Heading");
        assert_eq!(rules[2].id, "sub:c");
        assert_eq!(rules[3].summary, "Fallback");
        let report = check(repo.path(), false).unwrap();
        assert_eq!(report.checked, 4);
        assert_eq!(report.issues.len(), 6);
        assert!(report.issues[0].message.contains(".keel/rules/a.md"));
        assert!(
            report.issues[5]
                .message
                .starts_with("Invalid YAML frontmatter:")
        );
    }
}

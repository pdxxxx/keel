use crate::{
    evidence::{self, Handoff},
    git, linked, paths,
    paths::{read_text, relative, trim},
    repos,
};
use anyhow::{Result, bail};
use chrono::{Local, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::HashSet, fs};
use std::io::ErrorKind;
use std::path::Path;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    id: String,
    title: String,
    status: String,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repos: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    #[serde(flatten)]
    meta: Meta,
    dir: String,
    spec_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    distill_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    open_questions_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    acceptance: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Detail {
    #[serde(flatten)]
    record: Record,
    spec: String,
    #[serde(flatten)]
    handoff: Handoff,
}

fn record(root: &Path, dir: &Path, meta: Meta) -> Record {
    Record {
        meta,
        dir: relative(root, dir),
        spec_file: relative(root, &dir.join("spec.md")),
        distill_hint: None,
        open_questions_hint: None,
        acceptance: None,
        repo: None,
        root: None,
    }
}

fn read_meta(dir: &Path) -> Option<Meta> {
    let data: Value = serde_json::from_slice(&fs::read(dir.join("meta.json")).ok()?).ok()?;
    let status = data["status"].as_str()?;
    if !matches!(status, "open" | "done") {
        return None;
    }
    let repos = match data.get("repos") {
        None => Vec::new(),
        Some(value) => value
            .as_array()?
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .filter(|selector| !trim(selector).is_empty())
                    .map(str::to_owned)
            })
            .collect::<Option<_>>()?,
    };
    Some(Meta {
        id: data["id"].as_str()?.to_owned(),
        title: data["title"].as_str()?.to_owned(),
        status: status.to_owned(),
        created_at: data["createdAt"].as_str().unwrap_or_default().to_owned(),
        updated_at: data["updatedAt"].as_str().unwrap_or_default().to_owned(),
        repos,
    })
}

#[cfg(test)]
fn create(root: &Path, title: &str, slug: Option<&str>) -> Result<Record> {
    create_linked(root, title, slug, Vec::new())
}

pub(crate) fn create_linked(
    root: &Path,
    title: &str,
    slug: Option<&str>,
    repos: Vec<String>,
) -> Result<Record> {
    let title = trim(title);
    if title.is_empty() {
        bail!("Task title cannot be empty.");
    }
    let now = Local::now();
    let slug = paths::slug(
        slug.map(trim)
            .filter(|slug| !slug.is_empty())
            .unwrap_or(title),
        char::is_alphanumeric,
    );
    let slug = slug.trim_matches('-');
    let mut parts = slug.splitn(4, '-');
    let dated = [4, 2, 2].into_iter().all(|len| {
        parts
            .next()
            .is_some_and(|part| part.len() == len && part.bytes().all(|byte| byte.is_ascii_digit()))
    });
    let slug = if dated {
        parts.next().unwrap_or_default()
    } else {
        slug
    };
    let slug: String = if slug.is_empty() { "task" } else { slug }
        .chars()
        .take(48)
        .collect();
    let base = format!("{}-{slug}", now.format("%Y-%m-%d"));
    let tasks = root.join(".keel/tasks");
    crate::paths::check_write(root, &tasks)?;
    fs::create_dir_all(&tasks)?;
    let mut id = base.clone();
    let mut suffix = 2;
    let dir = loop {
        let dir = tasks.join(&id);
        if tasks.join("archive").join(&id).try_exists()? {
            id = format!("{base}-{suffix}");
            suffix += 1;
            continue;
        }
        match fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                id = format!("{base}-{suffix}");
                suffix += 1;
            }
            Err(error) => return Err(error.into()),
        }
    };
    let timestamp = now
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true);
    let meta = Meta {
        id,
        title: title.to_owned(),
        status: "open".into(),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        repos,
    };
    let mut spec = format!(
        "# {title}

## Goal

- What problem are we solving?

## Non-Goals

- What is explicitly out of scope?

## Open Questions

- List unresolved decisions as `- [ ] ...` and move settled ones into Decisions & Notes.

## Acceptance Criteria

- [ ] Concrete, verifiable outcome

## Decisions & Notes

- Record tradeoffs or links to `research/` notes here so they survive session compaction.
"
    );
    if !meta.repos.is_empty() {
        spec.push_str("\n## Linked Repositories\n\n- Record each repository’s role, cross-repository changes, and shared interfaces here. See `meta.json` for the selected repositories.\n");
    }
    fs::write(dir.join("spec.md"), spec)?;
    fs::write(
        dir.join("meta.json"),
        format!("{}\n", serde_json::to_string_pretty(&meta)?),
    )?;
    Ok(record(root, &dir, meta))
}

pub(crate) fn list(root: &Path, status: Option<&str>, archived: bool) -> Result<Vec<Record>> {
    let tasks = root.join(".keel/tasks");
    let mut records = Vec::new();
    let mut dirs = vec![tasks.clone()];
    if archived {
        dirs.push(tasks.join("archive"));
    }
    for dir in dirs {
        if !dir.try_exists()? {
            continue;
        }
        let mut entries = fs::read_dir(&dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if !entry.file_type()?.is_dir() || (dir == tasks && entry.file_name() == "archive") {
                continue;
            }
            let path = entry.path();
            if let Some(meta) = read_meta(&path)
                && status.is_none_or(|status| status == meta.status)
            {
                records.push(record(root, &path, meta));
            }
        }
    }
    records.sort_by(|left, right| right.meta.created_at.cmp(&left.meta.created_at));
    Ok(records)
}

// Prompt reminders only need counts. Do not load verification receipts or
// include the user's question text in a host prompt.
pub(crate) fn pending_questions(root: &Path) -> Result<Vec<(String, usize)>> {
    paths::check_write(root, &root.join(".keel/tasks"))?;
    let mut pending = list(root, Some("open"), false)?
        .into_iter()
        .filter_map(|record| {
            let spec = root.join(record.spec_file);
            paths::check_write(root, &spec).ok()?;
            let count = evidence::checklist(&read_text(&spec).ok()?).unresolved();
            (count > 0).then_some((record.meta.id, count))
        })
        .collect::<Vec<_>>();
    // Dated IDs give reminders a stable order even with missing or tied createdAt.
    pending.sort_unstable_by(|(left, _), (right, _)| right.cmp(left));
    Ok(pending)
}

fn find_task(root: &Path, id: &str) -> Result<Option<(std::path::PathBuf, Meta)>> {
    let parts: Vec<_> = id
        .split(['/', '\\'])
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    if id.starts_with(['/', '\\'])
        || id.contains('\0')
        || parts.is_empty()
        || parts.iter().any(|part| {
            *part == ".."
                || matches!(part.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
        })
    {
        bail!("Task not found: {id}");
    }
    let mut dir = root.join(".keel/tasks");
    dir.extend(parts);
    crate::paths::check_write(root, &dir.join("meta.json"))?;
    Ok(read_meta(&dir).map(|meta| (dir, meta)))
}

fn task(root: &Path, id: &str) -> Result<(std::path::PathBuf, Meta)> {
    find_task(root, id)?.ok_or_else(|| anyhow::anyhow!("Task not found: {id}"))
}

pub(crate) fn acceptance(root: &Path, id: &str, recording: bool) -> Result<evidence::Acceptance> {
    let (dir, _) = task(root, id)?;
    evidence::acceptance(root, &dir, recording)
}

pub(crate) fn task_repos(root: &Path, id: &str) -> Result<Vec<String>> {
    Ok(task(root, id)?.1.repos)
}

fn label(record: &mut Record, target: &repos::RepoTarget) {
    record.repo = Some(target.name.clone());
    record.root = Some(paths::display(&target.root));
}

pub(crate) fn list_selected(
    root: &Path,
    status: Option<&str>,
    archived: bool,
    options: linked::Options<'_>,
) -> Result<Value> {
    if !options.requested() {
        return Ok(json!(list(root, status, archived)?));
    }
    let selected = options.resolve(root)?;
    let mut records = Vec::new();
    for target in &selected.targets {
        for mut record in list(&target.root, status, archived)? {
            label(&mut record, target);
            records.push(record);
        }
    }
    Ok(linked::items(records, &selected))
}

pub(crate) fn show_selected(root: &Path, id: &str, options: linked::Options<'_>) -> Result<Value> {
    let qualified = id.rsplit_once(':');
    if qualified.is_none() && !options.requested() {
        return Ok(json!(show(root, id)?));
    }
    let (name, id) = qualified.map_or((None, id), |(name, id)| (Some(name), id));
    let selected = options.resolve(root)?;
    if name.is_none()
        && let Some((dir, meta)) = find_task(root, id)?
    {
        let mut detail = read_detail(root, &dir, meta)?;
        label(&mut detail.record, &selected.targets[0]);
        let mut value = json!(detail);
        linked::note_skips(&mut value, &selected);
        return Ok(value);
    }
    let by_name = name.map(|name| {
        selected
            .targets
            .iter()
            .filter(|target| linked::target_name(target, name))
            .collect::<Vec<_>>()
    });
    let additional;
    let targets = match (name, by_name) {
        (Some(name), Some(targets)) if targets.is_empty() => {
            additional = repos::resolve(root, &[name.to_owned()], false, options.locked_root)?;
            vec![
                additional
                    .targets
                    .last()
                    .expect("resolver includes the primary repository"),
            ]
        }
        (_, Some(targets)) => targets,
        _ => selected.targets.iter().skip(1).collect(),
    };
    let mut matching = Vec::new();
    for target in targets {
        if let Some((dir, meta)) = find_task(&target.root, id)? {
            matching.push((target, dir, meta));
        }
    }
    if matching.len() > 1 {
        let candidates = matching
            .iter()
            .map(|(target, _, _)| format!("{}:{id}", paths::display(&target.root)))
            .collect::<Vec<_>>()
            .join(", ");
        bail!("Ambiguous task {id}; qualify it with one of: {candidates}");
    }
    let Some((target, dir, meta)) = matching.pop() else {
        bail!("Task not found: {id}");
    };
    let mut detail = read_detail(&target.root, &dir, meta)?;
    label(&mut detail.record, target);
    let mut value = json!(detail);
    linked::note_skips(&mut value, &selected);
    Ok(value)
}

fn distill_hint(root: &Path) -> String {
    let mut hint = String::from(
        "Fixed a non-obvious cause or recurring regression? Add a gate for `keel verify` if it can be checked automatically; otherwise capture it with `keel rules add --paths`.",
    );
    let hotspots = git::hotspots(root, 100, 10);
    if hotspots.is_empty() {
        return hint;
    }
    let matching = |selection| {
        let changes = git::changed_files(root, selection).unwrap_or_default();
        hotspots
            .iter()
            .filter(|hotspot| changes.contains(&hotspot.file))
            .take(3)
            .map(|hotspot| hotspot.file.as_str())
            .collect::<Vec<_>>()
    };
    let mut paths = matching(git::Changes::Working);
    if paths.is_empty() {
        paths = matching(git::Changes::Head);
    }
    if !paths.is_empty() {
        hint.push_str(" Hotspots: ");
        hint.push_str(&paths.join(", "));
    }
    hint
}

pub(crate) fn update(root: &Path, id: &str, action: &str) -> Result<Record> {
    if !matches!(action, "done" | "reopen" | "archive") {
        bail!("Invalid action: expected done, reopen or archive")
    }
    let (dir, mut meta) = task(root, id)?;
    let checklist = if action == "done" {
        Some(evidence::acceptance(root, &dir, false)?)
    } else {
        None
    };
    crate::paths::check_write(root, &dir.join("meta.json"))?;
    let tasks = root.join(".keel/tasks");
    let archived = tasks.join("archive");
    let dest = if action == "archive" {
        let dest = archived.join(dir.strip_prefix(&tasks)?);
        crate::paths::check_write(root, &dest)?;
        if dir.starts_with(&archived) || dest.exists() {
            bail!("Archived task already exists: {id}")
        }
        fs::create_dir_all(dest.parent().unwrap())?;
        Some(dest)
    } else if action == "reopen" && dir.starts_with(&archived) {
        let name = dir.strip_prefix(&archived)?;
        anyhow::ensure!(name.components().count() == 1, "Invalid archive ID: {id}");
        let dest = tasks.join(name);
        paths::check_write(root, &dest)?;
        anyhow::ensure!(!dest.try_exists()?, "Active task already exists: {id}");
        Some(dest)
    } else {
        None
    };
    meta.status = if action == "reopen" { "open" } else { "done" }.to_owned();
    meta.updated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut source: Value = serde_json::from_slice(&fs::read(dir.join("meta.json"))?)?;
    source["status"] = json!(meta.status);
    source["updatedAt"] = json!(meta.updated_at);
    let bytes = format!("{}\n", serde_json::to_string_pretty(&source)?);
    if let Some(dest) = dest {
        fs::rename(&dir, &dest)?;
        if let Err(error) =
            crate::paths::write_bytes(&dest.join("meta.json"), bytes.as_bytes(), true)
        {
            fs::rename(&dest, &dir)?;
            return Err(error);
        }
        Ok(record(root, &dest, meta))
    } else {
        crate::paths::write_bytes(&dir.join("meta.json"), bytes.as_bytes(), true)?;
        let mut record = record(root, &dir, meta);
        if let Some(checklist) = checklist {
            record.distill_hint = Some(distill_hint(root));
            record.acceptance = Some(checklist.checklist());
            if checklist.unresolved > 0 {
                let count = checklist.unresolved;
                let noun = if count == 1 { "question" } else { "questions" };
                record.open_questions_hint = Some(format!(
                    "The task closed with {count} unresolved {noun}. Review Open Questions in spec.md."
                ));
            }
        }
        Ok(record)
    }
}

pub(crate) fn update_repos(
    root: &Path,
    id: &str,
    action: &str,
    selectors: &[String],
    locked_root: Option<&Path>,
) -> Result<Record> {
    anyhow::ensure!(matches!(action, "link" | "unlink"), "Invalid repository action");
    anyhow::ensure!(!selectors.is_empty(), "At least one repository selector is required");
    let (dir, mut meta) = task(root, id)?;
    let dest = dir.join("meta.json");
    crate::paths::check_write(root, &dest)?;
    let base = paths::canonicalize(root)?;
    let links = crate::config::load(&base)?.repos;
    if action == "link" {
        let requested = repos::resolve(&base, selectors, false, locked_root)?;
        let mut seen = HashSet::new();
        let mut seen_missing = HashSet::new();
        let mut references = Vec::new();
        for saved in &meta.repos {
            let existing = repos::resolve_with_task(
                &base, &[], false, std::slice::from_ref(saved), locked_root,
            )?;
            if let Some(target) = existing.targets.get(1) {
                if seen.insert(target.root.clone()) {
                    references.push(target.selection.clone());
                }
            } else if !existing.skipped_repos.is_empty()
                && seen_missing.insert(repos::selector_identity(&base, saved, &links, locked_root)?)
            {
                references.push(saved.clone());
            }
        }
        for target in requested.targets.into_iter().skip(1) {
            if seen.insert(target.root) {
                references.push(target.selection);
            }
        }
        meta.repos = references;
    } else {
        let identity = |value: &str| repos::selector_identity(&base, value, &links, locked_root);
        let removed = selectors.iter().map(|value| identity(value)).collect::<Result<HashSet<_>>>()?;
        meta.repos.retain(|saved| {
            !selectors.iter().any(|selector| trim(selector) == trim(saved))
                && !identity(saved).is_ok_and(|path| removed.contains(&path))
        });
    }
    meta.updated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    // Preserve independent metadata keys and never read or rewrite spec.md.
    let mut source: Value = serde_json::from_slice(&fs::read(&dest)?)?;
    let fields = source.as_object_mut().ok_or_else(|| anyhow::anyhow!("Invalid task metadata"))?;
    fields.insert("updatedAt".into(), json!(meta.updated_at));
    if meta.repos.is_empty() {
        fields.remove("repos");
    } else {
        fields.insert("repos".into(), json!(meta.repos));
    }
    let bytes = format!("{}\n", serde_json::to_string_pretty(&source)?);
    crate::paths::write_bytes(&dest, bytes.as_bytes(), true)?;
    Ok(record(root, &dir, meta))
}

pub(crate) fn show(root: &Path, id: &str) -> Result<Detail> {
    let (dir, meta) = task(root, id)?;
    read_detail(root, &dir, meta)
}

fn read_detail(root: &Path, dir: &Path, meta: Meta) -> Result<Detail> {
    crate::paths::check_write(root, &dir.join("spec.md"))?;
    let spec = read_text(&dir.join("spec.md"))?;
    Ok(Detail {
        record: record(root, dir, meta),
        handoff: evidence::handoff(root, dir, &spec)?,
        spec,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_deduplicate_and_unlink_is_possible_without_a_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("base");
        let peer = dir.path().join("peer");
        fs::create_dir_all(root.join(".keel")).unwrap();
        fs::create_dir_all(peer.join(".keel")).unwrap();
        fs::write(root.join(".keel/config.yaml"), "version: 1\nrepos: [{name: sdk, path: ../peer}]\n").unwrap();
        fs::write(peer.join(".keel/config.yaml"), "version: 1\n").unwrap();
        let item = create(&root, "Linked fixture", None).unwrap();
        let spec = root.join(&item.spec_file);
        let saved = "# Agent-written acceptance\r\nKeep this byte-for-byte.\r\n";
        fs::write(&spec, saved).unwrap();
        let (task_dir, _) = task(&root, &item.meta.id).unwrap();
        let meta_file = task_dir.join("meta.json");
        let mut raw: Value = serde_json::from_slice(&fs::read(&meta_file).unwrap()).unwrap();
        raw["customTag"] = json!("remains");
        fs::write(&meta_file, serde_json::to_vec(&raw).unwrap()).unwrap();
        let locked_root = paths::canonicalize(&root).unwrap();
        assert!(update_repos(&root, &item.meta.id, "link", &["sdk".into()], Some(&locked_root)).is_err());
        assert!(update_repos(&root, &item.meta.id, "link", &[], None).is_err());
        let updated = update_repos(&root, &item.meta.id, "link", &["sdk".into(), "../peer".into(), peer.to_string_lossy().into_owned()], None).unwrap();
        assert_eq!(updated.meta.repos, ["sdk"]);
        assert_eq!(updated.meta.status, "open");
        fs::remove_dir_all(&peer).unwrap();
        let unlinked = update_repos(&root, &item.meta.id, "unlink", &[peer.to_string_lossy().into_owned()], None).unwrap();
        assert!(unlinked.meta.repos.is_empty());
        assert_eq!(fs::read(spec).unwrap(), saved.as_bytes());
        let raw: Value = serde_json::from_slice(&fs::read(meta_file).unwrap()).unwrap();
        assert_eq!(raw["customTag"], "remains");
        assert!(raw.get("repos").is_none());
    }

    #[test]
    fn creation_matches_file_contract_and_reserves_unique_ids() {
        let repo = tempfile::tempdir().unwrap();
        let record = create(repo.path(), "  发布  ", None).unwrap();
        assert!(record.meta.id.ends_with("-发布"));
        assert_eq!(record.meta.title, "发布");
        assert!(
            create(repo.path(), "发布", Some("  "))
                .unwrap()
                .meta
                .id
                .ends_with("-发布-2")
        );
        let long = "X".repeat(60);
        let record = create(repo.path(), "long", Some(&long)).unwrap();
        assert_eq!(record.meta.id.len(), 11 + 48);
        assert_eq!(record.meta.created_at.len(), 24);
        let bytes = fs::read_to_string(repo.path().join(&record.dir).join("meta.json")).unwrap();
        assert!(bytes.starts_with("{\n  \"id\":"));
        assert!(bytes.ends_with("}\n"));
        assert_eq!(
            show(repo.path(), &record.meta.id).unwrap().spec,
            fs::read_to_string(repo.path().join(&record.spec_file)).unwrap()
        );
        assert!(show(repo.path(), "../outside").is_err());
    }

    #[test]
    fn dated_slugs_use_todays_prefix_and_give_the_full_budget_to_the_body() {
        let repo = tempfile::tempdir().unwrap();
        let today = Local::now().format("%Y-%m-%d").to_string();
        let dated = create(repo.path(), "same date", Some(&format!("{today}-Foo"))).unwrap();
        let day = &dated.meta.id[..10];
        assert_eq!(dated.meta.id, format!("{day}-foo"));
        assert_eq!(
            create(repo.path(), "other date", Some("2000-01-02-foo"))
                .unwrap()
                .meta
                .id,
            format!("{day}-foo-2")
        );
        assert_eq!(
            create(repo.path(), "date only", Some("2000-01-02"))
                .unwrap()
                .meta
                .id,
            format!("{day}-task")
        );
        assert_eq!(
            create(
                repo.path(),
                "long",
                Some(&format!("2000-01-02-{}", "X".repeat(60)))
            )
            .unwrap()
            .meta
            .id,
            format!("{day}-{}", "x".repeat(48))
        );
    }

    #[test]
    fn distill_hint_is_returned_on_done_and_never_persisted() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let created = create(root, "verify its record", None).unwrap();
        let id = &created.meta.id;
        assert!(created.distill_hint.is_none());
        let done = update(root, id, "done").unwrap();
        let hint = done.distill_hint.unwrap();
        assert!(hint.contains("`keel verify`"));
        assert!(hint.contains("`keel rules add --paths`"));
        assert!(!hint.contains("Hotspots:"));
        assert!(
            !fs::read_to_string(root.join(&created.dir).join("meta.json"))
                .unwrap()
                .contains("distillHint")
        );
        assert!(show(root, id).unwrap().record.distill_hint.is_none());
        assert!(
            list(root, Some("done"), false).unwrap()[0]
                .distill_hint
                .is_none()
        );
        assert!(update(root, id, "reopen").unwrap().distill_hint.is_none());
        assert!(update(root, id, "archive").unwrap().distill_hint.is_none());
    }

    #[test]
    fn archived_and_malformed_metadata_preserve_list_semantics() {
        let repo = tempfile::tempdir().unwrap();
        let tasks = repo.path().join(".keel/tasks");
        for (name, json) in [
            (
                "ok",
                r#"{"id":"ok","title":"Active","status":"open","createdAt":2}"#,
            ),
            ("bad", "{"),
            (
                "bad-status",
                r#"{"id":"x","title":"X","status":"archived"}"#,
            ),
            (
                "archive/old",
                r#"{"id":"old","title":"Old","status":"done","createdAt":"2025-01"}"#,
            ),
        ] {
            fs::create_dir_all(tasks.join(name)).unwrap();
            fs::write(tasks.join(name).join("meta.json"), json).unwrap();
        }
        let records = list(repo.path(), None, true).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].dir, ".keel/tasks/archive/old");
        assert_eq!(records[1].meta.created_at, "");
        assert!(list(repo.path(), Some("done"), false).unwrap().is_empty());
    }
}

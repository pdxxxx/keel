use super::{
    FileState, HttpStatus, Search, Settings, State, bounded_read, check_cancel, hash, hydrate,
    safe_file, scan,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

pub(super) fn recoverable(error: &anyhow::Error) -> bool {
    if let Some(status) = error.downcast_ref::<HttpStatus>() {
        return matches!(status.status, 404 | 408 | 429 | 500..=599);
    }
    matches!(
        error.to_string().as_str(),
        "Remote context unavailable (network or timeout)"
            | "Cannot read remote context response"
            | "Search budget exhausted"
    )
}

pub(super) struct View {
    settings: Settings,
    prior: State,
    files: BTreeMap<String, FileState>,
}

impl View {
    pub(super) fn new(settings: Settings, prior: State) -> Self {
        Self {
            settings,
            prior,
            files: BTreeMap::new(),
        }
    }

    pub(super) fn prepare(
        &mut self,
        root: &Path,
        filters: &globset::GlobSet,
        cancel: Option<&AtomicBool>,
    ) -> Result<()> {
        let mut skipped = 0;
        self.files = scan(
            root,
            &self.settings,
            &self.prior.files,
            cancel,
            None,
            Some(&mut skipped),
        )?;
        if !filters.is_empty() {
            self.files.retain(|path, _| filters.is_match(path));
        }
        ensure!(
            skipped == 0,
            "{skipped} local paths changed or were unreadable"
        );
        Ok(())
    }

    pub(super) fn matches(
        &self,
        root: &Path,
        key: &str,
        request: &Search<'_>,
        all: bool,
        cancel: Option<&AtomicBool>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        let query = request.query.trim().to_lowercase();
        let terms = query
            .split_whitespace()
            .filter(|term| term.len() >= 3)
            .take(16)
            .collect::<Vec<_>>();
        for (path, file) in &self.files {
            check_cancel(cancel)?;
            if !all
                && self.prior.snapshot.is_some()
                && self
                    .prior
                    .files
                    .get(path)
                    .is_some_and(|old| old.hash == file.hash)
            {
                continue;
            }
            let Ok(bytes) = safe_file(root, path).and_then(|real| bounded_read(&real)) else {
                warnings.push("Skipped a file removed during local search".into());
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            if text.contains('\0') || query.is_empty() {
                continue;
            }
            let mut best = (0, 0);
            for (index, line) in text.lines().enumerate() {
                let lower = line.to_lowercase();
                let score = if lower
                    .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
                    .any(|word| word == query)
                {
                    if definition(&lower, &query) { 100 } else { 80 }
                } else if lower.contains(&query) {
                    60
                } else {
                    terms.iter().filter(|term| lower.contains(**term)).count()
                };
                if score > best.0 {
                    best = (score, index + 1);
                }
                if score == 100 {
                    break;
                }
            }
            if best.0 == 0 && path.to_lowercase().contains(&query) && !text.is_empty() {
                best = (30, 1);
            }
            if best.0 == 0 {
                continue;
            }
            let end = (best.1 + 5).min(text.lines().count());
            result.push(json!({"kind":"code","workspaceKey":key,"path":path,"startLine":best.1,"endLine":end,
                "blobHash":hash(&bytes),"score":best.0,"reason":"current_worktree","source":"local"}));
            if result.len() > request.limit.saturating_mul(2).max(32) {
                result.sort_by_key(|hit| {
                    std::cmp::Reverse(hit["score"].as_u64().unwrap_or_default())
                });
                result.truncate(request.limit);
            }
        }
        Ok(result)
    }

    pub(super) fn hydrate_current(
        &self,
        root: &Path,
        pointer: &Value,
        request: &Search<'_>,
        budget: usize,
    ) -> Result<Value> {
        let path = pointer["path"].as_str().context("Missing hit path")?;
        ensure!(self.files.contains_key(path), "Path removed or excluded");
        let mut current = pointer.clone();
        let mut relocated = false;
        for _attempt in 0..2 {
            let bytes = bounded_read(&safe_file(root, path)?)?;
            let digest = hash(&bytes);
            if current["blobHash"] != digest {
                let text = std::str::from_utf8(&bytes)?;
                ensure!(!text.contains('\0'), "Binary change");
                let symbol = pointer["symbol"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(request.query.trim());
                let needle = symbol.rsplit("::").next().unwrap_or(symbol).to_lowercase();
                ensure!(!needle.is_empty(), "No anchor");
                let mut location = None;
                for (index, line) in text.lines().enumerate() {
                    let lower = line.to_lowercase();
                    if lower
                        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
                        .any(|word| word == needle)
                        || (pointer.get("symbol").is_none() && lower.contains(&needle))
                    {
                        location.get_or_insert(index + 1);
                        if definition(&lower, &needle) {
                            location = Some(index + 1);
                            break;
                        }
                    }
                }
                let start = location.context("Stale hit has no current anchor")?;
                let span = pointer["endLine"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_sub(pointer["startLine"].as_u64().unwrap_or(0))
                    .min(30) as usize;
                current["startLine"] = json!(start);
                current["endLine"] = json!((start + span).min(text.lines().count()));
                current["blobHash"] = json!(digest);
                current["source"] = json!("local");
                relocated = true;
            }
            let mut hit = hydrate(root, &current, "code", budget)?;
            if hit["stale"] == false {
                hit["stale"] = json!(relocated);
                if hit.get("source").is_none() {
                    hit["source"] = json!("remote");
                }
                return Ok(hit);
            }
        }
        anyhow::bail!("File changed during hydration")
    }
}

fn definition(line: &str, name: &str) -> bool {
    let Some((prefix, _)) = line.split_once(name) else {
        return false;
    };
    matches!(
        prefix.split_whitespace().last(),
        Some(
            "fn" | "def"
                | "func"
                | "function"
                | "class"
                | "struct"
                | "enum"
                | "trait"
                | "interface"
                | "type"
                | "const"
                | "let"
        )
    )
}

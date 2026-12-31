mod auto;
mod gain;
mod ledger;
mod private;
mod select;
mod sync;
#[cfg(test)]
mod tests;
mod transcript;
#[cfg(test)]
mod v5_tests;

use crate::{context_client, paths};
use anyhow::{Context, Result, ensure};
pub(crate) use auto::worker;
use chrono::Utc;
pub(crate) use gain::gain;
pub(crate) use ledger::Snapshot;
use ledger::{Ledger, Run};
use serde::Serialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
};
pub(crate) use transcript::{Recovery, Stream, Transcript, chunks};

const UNAVAILABLE: &str = "Compact output unavailable or expired for this repository";
const ROOT: &str = "Compact requires a real, marked repository outside HOME";

#[derive(PartialEq)]
enum Storage {
    Disabled,
    Counts,
    Output,
}

fn storage() -> Storage {
    match env::var("KEEL_COMPACT_STORAGE").as_deref() {
        Err(env::VarError::NotPresent) | Ok("full") => Storage::Output,
        Ok("counts") => Storage::Counts,
        _ => Storage::Disabled,
    }
}

pub(crate) fn automatic_reporting(root: &Path) -> bool {
    Project::open(root).is_ok() && context_client::usage::automatic(root).is_some()
}

struct Project {
    root: PathBuf,
    key: String,
}

impl Project {
    fn open(root: &Path) -> Result<Self> {
        ensure!(
            storage() != Storage::Disabled,
            "Compact storage disabled by KEEL_COMPACT_STORAGE"
        );
        ensure!(root.is_absolute(), ROOT);
        let (root, key) = context_client::workspace(root).map_err(|_| anyhow::anyhow!(ROOT))?;
        ensure!(root.is_dir() && root.to_str().is_some(), ROOT);
        #[cfg(unix)]
        ensure!(!root.as_os_str().as_encoded_bytes().contains(&b'\\'), ROOT);
        let marker = |name: &str| {
            let path = root.join(name);
            paths::check_write(&root, &path).is_ok()
                && fs::symlink_metadata(path).is_ok_and(|metadata| {
                    metadata.is_file() || (name == ".git" && metadata.is_dir())
                })
        };
        ensure!(marker(".keel/config.yaml") || marker(".git"), ROOT);
        Ok(Self { root, key })
    }
}

pub(crate) fn record(
    root: &Path,
    family: &str,
    input_chars: u64,
    output_chars: u64,
    retained: Option<Transcript>,
) -> Result<Option<String>> {
    let mode = storage();
    if mode == Storage::Disabled {
        return Ok(None);
    }
    let project = Project::open(root)?;
    let (locked, mut ledger) = Ledger::open(&project.root, true)?;
    // Discard oversized stages before fsync and publication. The aggregate
    // run is still recorded, without evicting other recoverable captures.
    let payload = retained
        .filter(|text| mode == Storage::Output && text.fits_budget(ledger.budget()))
        .and_then(|text| text.publish(locked.as_ref()?).ok());
    let (destination, automatic) = context_client::usage::binding(&project.root);
    let run = Run {
        workspace: &project.key,
        destination: destination.clone(),
        family,
        input_chars,
        output_chars,
        transcript: payload.clone(),
    };
    let result = ledger.record(run, Utc::now()).and_then(|id| {
        ledger.save(&locked)?;
        Ok(id)
    });
    if result.is_ok()
        && automatic
        && let (Some(store), Some(scope)) = (&locked, destination)
    {
        let ticket = auto::reserve(store, &scope);
        drop(locked);
        auto::launch(&project, ticket);
    } else if result.is_err()
        && let (Some(store), Some((id, payload))) = (locked, payload)
        && let Ok(current) = store.read()
        && !current.is_some_and(|bytes| bytes.windows(id.len()).any(|part| part == id.as_bytes()))
    {
        let _ = store.discard(&id, &payload);
    }
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutputInfo {
    output_id: String,
    family: String,
    created_at_unix: i64,
    partial: bool,
    redacted: bool,
}

pub(crate) fn list(root: &Path) -> Result<Vec<OutputInfo>> {
    list_project(Project::open(root)?, usize::MAX)
}

fn list_project(project: Project, limit: usize) -> Result<Vec<OutputInfo>> {
    let (locked, mut ledger) = Ledger::open(&project.root, false)?;
    let now = Utc::now();
    // Recovery changes eviction order, but listings still show newest captures first.
    ledger.entries.sort_by_key(|entry| entry.created);
    let sources: std::collections::HashSet<_> = ledger
        .buckets
        .iter()
        .filter(|bucket| bucket.snapshot.workspace_key == project.key)
        .map(|bucket| &bucket.snapshot.source_id)
        .collect();
    Ok(ledger
        .entries
        .into_iter()
        .rev()
        .filter(|entry| entry.current(now) && sources.contains(&entry.source_id))
        .filter(|entry| {
            entry.payload.as_ref().is_none_or(|payload| {
                locked
                    .as_ref()
                    .is_some_and(|store| store.output(&entry.id, payload.bytes).is_ok())
            })
        })
        .take(limit)
        .map(|entry| OutputInfo {
            output_id: entry.id,
            family: entry.family,
            created_at_unix: entry.created,
            partial: entry.partial,
            redacted: entry.redacted,
        })
        .collect())
}

fn line_range(value: &str) -> Result<(usize, usize)> {
    const INVALID: &str = "Expected --lines A:B with 1 <= A <= B";
    let (start, end) = value.split_once(':').context(INVALID)?;
    let number = |value: &str| {
        value
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| value.parse::<usize>().ok())
            .flatten()
    };
    let start = number(start).context(INVALID)?;
    let end = number(end).context(INVALID)?;
    ensure!(start >= 1 && start <= end, INVALID);
    Ok((start, end))
}

pub(crate) fn show(root: &Path, id: &str, full: bool, lines: Option<&str>) -> Result<Recovery> {
    recover(Project::open(root)?, id, full, lines)
}

fn recover(project: Project, id: &str, full: bool, lines: Option<&str>) -> Result<Recovery> {
    ensure!(
        (8..=32).contains(&id.len()) && ledger::hex(id, id.len()),
        UNAVAILABLE
    );
    let range = lines.map(line_range).transpose()?;
    let (locked, mut ledger) = Ledger::open(&project.root, false)?;
    let now = Utc::now();
    let mut index = None;
    let mut expired = false;
    for (i, entry) in ledger.entries.iter().enumerate() {
        if !entry.id.starts_with(id)
            || !ledger.buckets.iter().any(|bucket| {
                bucket.snapshot.workspace_key == project.key && entry.matches(&bucket.snapshot)
            })
        {
            continue;
        }
        if !entry.current(now) {
            expired = true;
            continue;
        }
        ensure!(
            index.is_none(),
            "Ambiguous output ID prefix; provide more hex characters"
        );
        index = Some(i);
    }
    let Some(index) = index else {
        if expired {
            ledger.save_recovery(locked, now)?;
        }
        anyhow::bail!(UNAVAILABLE);
    };
    let entry = ledger.entries.swap_remove(index);
    drop(ledger);
    Recovery::open(locked.context(UNAVAILABLE)?, project, entry, full, range)
}

pub(crate) struct OutputProject(Project);

impl OutputProject {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        ensure!(storage() == Storage::Output, UNAVAILABLE);
        let project = Project::open(root)?;
        ensure!(project.root == root, UNAVAILABLE);
        Ok(Self(project))
    }

    pub(crate) fn available(&self) -> bool {
        private::Locked::open(&self.0.root, false).is_ok()
    }

    pub(crate) fn list(self, limit: usize) -> Result<Vec<OutputInfo>> {
        list_project(self.0, limit)
    }

    pub(crate) fn show(self, id: &str, lines: Option<&str>) -> Result<Recovery> {
        recover(self.0, id, false, lines)
    }

    pub(crate) fn select(
        self,
        id: &str,
        file: Option<&str>,
        literal: Option<&str>,
        errors: bool,
    ) -> Result<Recovery> {
        let filter = select::Filter::new(file, literal, errors)?;
        let mut recovery = recover(self.0, id, true, None)?;
        recovery.filter = Some(filter);
        Ok(recovery)
    }
}

pub(crate) struct Credit {
    project: Project,
    entry: ledger::Entry,
}

impl Credit {
    pub(crate) fn commit(self, schedule: bool) -> Result<()> {
        let project = Project::open(&self.project.root)?;
        ensure!(
            project.root == self.project.root && project.key == self.project.key,
            UNAVAILABLE
        );
        let (locked, mut current) = Ledger::open(&project.root, false)?;
        let now = Utc::now();
        let index = current
            .entries
            .iter()
            .position(|entry| entry.same_capture(&self.entry) && entry.current(now))
            .context(UNAVAILABLE)?;
        let most_recent = index + 1 == current.entries.len();
        let entry = &mut current.entries[index];
        let bucket = current
            .buckets
            .iter_mut()
            .find(|bucket| {
                bucket.snapshot.workspace_key == project.key && entry.matches(&bucket.snapshot)
            })
            .context(UNAVAILABLE)?;
        if entry.recovered && most_recent {
            return Ok(());
        }
        if let Some(payload) = &entry.payload {
            locked
                .as_ref()
                .context(UNAVAILABLE)?
                .output(&entry.id, payload.bytes)?;
        }
        let first = !entry.recovered;
        if first {
            entry.recovered = true;
            bucket.snapshot.recovered_runs += 1;
            bucket.snapshot.revision += 1;
        }
        let destination = bucket.destination.clone();
        current.entries[index..].rotate_left(1);
        current.save_recovery(locked, now)?;
        if first
            && schedule
            && let Some(scope) = destination
            && context_client::usage::automatic(&project.root).as_ref() == Some(&scope)
            && let Ok(Some(store)) = private::Locked::open(&project.root, false)
        {
            let ticket = auto::reserve(&store, &scope);
            drop(store);
            auto::launch(&project, ticket);
        }
        Ok(())
    }
}

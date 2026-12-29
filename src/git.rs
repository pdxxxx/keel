use crate::paths::{display, posix};
use command_group::CommandGroup;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

// A status check on the prompt path has one deadline, including pipe draining.
// Never wait for a stalled reader after terminating the process group.
fn bounded_output(command: &mut Command, budget: Duration) -> Option<Vec<u8>> {
    if budget.is_zero() {
        return None;
    }
    let start = Instant::now();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    let mut group = command.group().kill_on_drop(true).spawn().ok()?;
    #[cfg(not(windows))]
    let mut group = command.group_spawn().ok()?;
    let result = (|| {
        let pipe = group.inner().stdout.take()?;
        let reader = thread::Builder::new()
            .spawn(move || {
                // A very large worktree can skip this optional signal.
                const CAP: u64 = 2 * 1024 * 1024;
                let mut bytes = Vec::new();
                pipe.take(CAP + 1).read_to_end(&mut bytes).ok()?;
                (bytes.len() <= CAP as usize).then_some(bytes)
            })
            .ok()?;
        loop {
            let remaining = budget.checked_sub(start.elapsed())?;
            if let Some(status) = group.inner().try_wait().ok()?
                && reader.is_finished()
            {
                return status
                    .success()
                    .then(|| reader.join().ok().flatten())
                    .flatten();
            }
            thread::sleep(remaining.min(Duration::from_millis(2)));
        }
    })();
    if result.is_none() {
        let _ = group.kill();
        let _ = group.inner().try_wait();
    }
    result
}

pub(crate) fn prompt_changes(root: &Path, timeout_ms: u64) -> Option<Vec<String>> {
    // Porcelain paths are top-level relative, even in a nested Keel project.
    let top = root.ancestors().find(|dir| dir.join(".git").exists())?;
    let bytes = bounded_output(
        Command::new("git")
            .current_dir(root)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args([
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--",
                ".",
            ]),
        Duration::from_millis(timeout_ms),
    )?;
    let prefix = root.strip_prefix(top).ok()?;
    Some(
        bytes
            .split(|b| *b == 0)
            .filter_map(|row| {
                let name = String::from_utf8_lossy(row.get(3..)?);
                Path::new(name.as_ref())
                    .strip_prefix(prefix)
                    .ok()
                    .map(display)
            })
            .collect(),
    )
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeIdentity {
    pub is_worktree: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub common_root_hash: Option<String>,
}

pub(crate) fn worktree_identity(root: &Path) -> WorktreeIdentity {
    let detect = || -> Option<WorktreeIdentity> {
        if git(root, &["rev-parse", "--is-inside-work-tree"])?.trim() != "true" { return None; }
        let git_dir = git(root, &["rev-parse", "--git-dir"])?;
        let common_dir = git(root, &["rev-parse", "--git-common-dir"])?;
        let git_dir = crate::paths::canonicalize(root.join(git_dir.trim_end_matches(['\r', '\n']))).ok()?;
        let common_dir = crate::paths::canonicalize(root.join(common_dir.trim_end_matches(['\r', '\n']))).ok()?;
        Some(WorktreeIdentity {
            is_worktree: git_dir != common_dir,
            common_root_hash: Some(format!("{:x}", Sha256::digest(display(&common_dir).as_bytes()))),
        })
    };
    detect().unwrap_or_default()
}

#[derive(PartialEq, Eq)]
pub(crate) struct WorktreeRegistry {
    pub common: PathBuf,
    pub main: PathBuf,
    pub registered: BTreeSet<PathBuf>,
}

pub(crate) fn worktree_registry(root: &Path) -> Option<WorktreeRegistry> {
    let run = |args: &[&str]| {
        let bytes = bounded_output(
            Command::new("git")
                .current_dir(root)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .args(args),
            Duration::from_secs(2),
        )?;
        String::from_utf8(bytes).ok()
    };
    if !root.join(".git").exists() {
        return None;
    }
    let directory = run(&["rev-parse", "--git-common-dir"])?;
    let common =
        crate::paths::canonicalize(root.join(directory.trim_end_matches(['\r', '\n']))).ok()?;
    let list = run(&["worktree", "list", "--porcelain", "-z"])?;
    let mut main = None;
    let mut registered = BTreeSet::new();
    for record in list.strip_suffix("\0\0")?.split("\0\0") {
        let mut fields = record.split('\0');
        let path = Path::new(fields.next()?.strip_prefix("worktree ")?);
        if !path.is_absolute() || fields.clone().any(|field| field == "bare") {
            return None;
        }
        let locked = fields.clone().any(|field| field.starts_with("locked"));
        if !locked && fields.any(|field| field.starts_with("prunable")) {
            main.as_ref()?;
            continue;
        }
        let path = crate::paths::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if main.is_none() {
            main = Some(path.clone());
        }
        if !registered.insert(path) {
            return None;
        }
    }
    let main = main?;
    (registered.contains(root) && main.is_dir()).then_some(WorktreeRegistry {
        common,
        main,
        registered,
    })
}

/// Non-bare, existing worktrees belonging to the repository containing root.
pub(crate) fn worktree_roots(root: &Path) -> Vec<PathBuf> {
    if !root
        .ancestors()
        .any(|ancestor| ancestor.join(".git").exists())
    {
        return Vec::new();
    }
    let Some(list) = git(root, &["worktree", "list", "--porcelain", "-z"]) else {
        return Vec::new();
    };
    let mut found = BTreeSet::new();
    for record in list.split("\0\0") {
        let mut fields = record.split('\0');
        let Some(path) = fields
            .next()
            .and_then(|field| field.strip_prefix("worktree "))
        else {
            continue;
        };
        if fields.any(|field| field == "bare" || field.starts_with("prunable")) {
            continue;
        }
        let path = Path::new(path);
        if path.is_absolute()
            && let Ok(path) = crate::paths::canonicalize(path)
            && path.is_dir()
        {
            found.insert(path);
        }
    }
    found.into_iter().collect()
}

struct Scope {
    top: PathBuf,
    prefix: String,
}

impl Scope {
    fn new(root: &Path) -> Option<Self> {
        let path = git(root, &["rev-parse", "--show-toplevel"])?;
        let top = PathBuf::from(path.trim_end_matches(['\r', '\n']));
        let root = root.canonicalize().ok()?;
        let relative = display(root.strip_prefix(top.canonicalize().ok()?).ok()?);
        let prefix = if relative.is_empty() {
            relative
        } else {
            format!("{relative}/")
        };
        Some(Self { top, prefix })
    }
    fn local(&self, name: &str) -> Option<String> {
        name.strip_prefix(&self.prefix)
            .filter(|name| !name.is_empty())
            .map(posix)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Changes<'a> {
    Working,
    Staged,
    Base(&'a str),
    Head,
}

#[derive(Debug)]
pub(crate) struct NoWorktree(pub(crate) String);

impl std::fmt::Display for NoWorktree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cannot locate Git worktree in {}", self.0)
    }
}

impl std::error::Error for NoWorktree {}

pub(crate) fn changed_files(
    root: &Path,
    selection: Changes<'_>,
) -> anyhow::Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    let Some(scope) = Scope::new(root) else {
        return Err(NoWorktree(display(root)).into());
    };
    let mut collect = |args: &[&str]| -> anyhow::Result<()> {
        let output = git(&scope.top, args)
            .ok_or_else(|| anyhow::anyhow!("git {} failed", args.join(" ")))?;
        paths.extend(output.split('\0').filter_map(|file| scope.local(file)));
        Ok(())
    };
    match selection {
        Changes::Working => {
            collect(&["diff", "--no-renames", "--name-only", "-z"])?;
            collect(&["diff", "--cached", "--no-renames", "--name-only", "-z"])?;
            collect(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        }
        Changes::Staged => collect(&["diff", "--cached", "--no-renames", "--name-only", "-z"])?,
        Changes::Base(base) => {
            collect(&[
                "diff",
                "--no-renames",
                "--name-only",
                "-z",
                "--end-of-options",
                &format!("{base}...HEAD"),
                "--",
            ])?;
            collect(&["diff", "--no-renames", "--name-only", "-z"])?;
        }
        Changes::Head => collect(&[
            "diff-tree",
            "--root",
            "--first-parent",
            "-m",
            "-r",
            "--no-commit-id",
            "--no-renames",
            "--name-only",
            "-z",
            "HEAD",
            "--",
        ])?,
    }
    Ok(paths)
}

#[derive(Serialize)]
struct Fix {
    hash: String,
    subject: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hotspot {
    pub(crate) file: String,
    score: usize,
    touches: usize,
    pub(crate) fix_touches: usize,
    #[serde(skip)]
    bulk_touches: usize,
    recent_fixes: Vec<Fix>,
}

pub(crate) fn hotspots(root: &Path, commits: usize, limit: usize) -> Vec<Hotspot> {
    let Some(scope) = Scope::new(root) else {
        return vec![];
    };
    let Some(log) = git(
        &scope.top,
        &[
            "log",
            &format!("-n{commits}"),
            "--no-color",
            "--no-decorate",
            "--no-notes",
            "--format=format:%x00%H%x00%s%x00",
            "--name-only",
            "-z",
            "--",
        ],
    ) else {
        return vec![];
    };
    let mut fields = log.split('\0').peekable();
    let mut files = HashMap::new();
    while let Some(hash) = fields.find(|field| !field.is_empty()) {
        let Some(subject) = fields.next() else { break };
        let fix = ["修复", "修正", "回滚", "纠错"]
            .iter()
            .any(|word| subject.contains(word))
            || subject
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .any(|word| {
                    matches!(
                        word.to_ascii_lowercase().as_str(),
                        "fix" | "bug" | "revert" | "hotfix" | "patch"
                    )
                });
        let mut touched = BTreeSet::new();
        let mut first = true;
        while let Some(field) = fields.next_if(|field| !field.is_empty()) {
            let file = if first {
                field.strip_prefix('\n').unwrap_or(field)
            } else {
                field
            };
            first = false;
            if let Some(local) = scope.local(file) {
                touched.insert(local);
            }
        }
        let bulk = touched.len() >= 30;
        for file in touched {
            let item = files.entry(file.clone()).or_insert_with(|| Hotspot {
                file,
                score: 0,
                touches: 0,
                fix_touches: 0,
                bulk_touches: 0,
                recent_fixes: vec![],
            });
            item.touches += 1;
            item.bulk_touches += usize::from(bulk);
            if fix {
                item.fix_touches += 1;
                if item.recent_fixes.len() < 3 {
                    item.recent_fixes.push(Fix {
                        hash: hash.chars().take(8).collect(),
                        subject: subject.to_owned(),
                    });
                }
            }
            item.score = item.fix_touches * 3 + item.touches;
        }
    }
    let mut hits: Vec<_> = files
        .into_values()
        .filter(|item| root.join(&item.file).is_file())
        .collect();
    hits.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.file.encode_utf16().cmp(right.file.encode_utf16()))
    });
    hits.truncate(limit);
    hits
}

/// Context prioritizes the current change. The standalone activity ranking
/// retains its documented score and tie-break order.
pub(crate) fn related_hotspots(
    root: &Path,
    planned: &[String],
    targets: &[String],
    limit: usize,
) -> Vec<Hotspot> {
    use std::cmp::Reverse;
    let mut hits = hotspots(root, 100, usize::MAX);
    let planned = planned.iter().collect::<std::collections::HashSet<_>>();
    let targets = targets.iter().collect::<std::collections::HashSet<_>>();
    hits.sort_by_key(|hit| {
        (
            !planned.contains(&hit.file),
            !targets.contains(&hit.file),
            hit.file.ends_with(".md"),
            Reverse(hit.fix_touches),
            Reverse(hit.touches - hit.bulk_touches),
        )
    });
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    use std::fs::{self, File};

    fn fixture(role: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "git::prompt_tests::process_group_timeout_includes_a_descendant_holding_stdout",
                "--nocapture",
            ])
            .env("KEEL_GIT_TIMEOUT_FIXTURE", role);
        command
    }

    #[test]
    fn process_group_timeout_includes_a_descendant_holding_stdout() {
        match std::env::var("KEEL_GIT_TIMEOUT_FIXTURE").as_deref() {
            Ok("parent") => {
                assert!(fixture("child").status().unwrap().success());
                return;
            }
            Ok("child") => {
                let held = File::create_new("held").unwrap();
                held.lock().unwrap();
                fs::write("ready", b"ok").unwrap();
                thread::sleep(Duration::from_secs(60));
                return;
            }
            _ => {}
        }
        let repo = tempfile::tempdir().unwrap();
        let mut slow = fixture("parent");
        slow.current_dir(repo.path());
        // The budget includes starting both processes. The descendant inherits
        // stdout and owns the lock until the process group is terminated.
        let budget = Duration::from_secs(12);
        let start = Instant::now();
        assert!(bounded_output(&mut slow, budget).is_none());
        assert!(start.elapsed() >= budget);
        assert!(repo.path().join("ready").is_file(), "descendant never ran");
        let held = File::options()
            .read(true)
            .write(true)
            .open(repo.path().join("held"))
            .unwrap();
        loop {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "descendant still running"
            );
            match held.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
                Err(err) => panic!("cannot check descendant lock: {err}"),
            }
        }
        let mut version = Command::new("git");
        version.arg("--version");
        assert!(bounded_output(&mut version, Duration::from_secs(30)).is_some());
    }
}

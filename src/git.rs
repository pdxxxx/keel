use crate::paths::{display, posix};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

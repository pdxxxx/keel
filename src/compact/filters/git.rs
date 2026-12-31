use super::{CompactConfig, Output, is_proof_or_critical};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

pub(super) fn status(text: &str, c: &CompactConfig) -> Output {
    static COUNTS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(ahead|behind)(?: of '.+?' by)? ([0-9]+)").unwrap());
    let mut out = Output::default();
    let mut branch = None;
    let mut ahead = None;
    let mut behind = None;
    let mut section = "modified";
    let mut files = BTreeMap::<&str, Vec<&str>>::new();
    for row in text.lines() {
        let line = row.trim();
        if let Some(name) = line.strip_prefix("On branch ") {
            branch = Some(name);
        } else if line.starts_with("## ")
            || line.starts_with("Your branch ")
            || line.starts_with("and have ")
        {
            if let Some(name) = line.strip_prefix("## ") {
                branch = Some(name.split("...").next().unwrap_or(name));
            } else {
                out.omitted += 1;
            }
            for cap in COUNTS.captures_iter(line) {
                let count = cap[2].to_string();
                if &cap[1] == "ahead" {
                    ahead = Some(count);
                } else {
                    behind = Some(count);
                }
            }
            if let Some(rest) = line.strip_prefix("and have ")
                && let Some((a, b)) = rest.split_once(" and ")
            {
                ahead = Some(a.to_owned());
                behind = b.split_whitespace().next().map(str::to_owned);
            }
        } else if let Some((xy, path)) = row.split_once(' ')
            && matches!(xy, "AA" | "DD" | "AU" | "UA" | "UD" | "DU" | "UU")
        {
            files.entry("conflicts").or_default().push(path);
        } else if is_proof_or_critical(row) {
            out.push(row);
        } else if let Some(label) = match line {
            "Changes to be committed:" => Some("staged"),
            "Changes not staged for commit:" => Some("modified"),
            "Untracked files:" => Some("untracked"),
            "Unmerged paths:" => Some("conflicts"),
            _ => None,
        } {
            section = label;
            out.omitted += 1;
        } else if line.is_empty()
            || line.starts_with("(use ")
            || line.starts_with("no changes added")
            || line.starts_with("nothing added")
        {
            out.omitted += 1;
        } else if let Some((xy, path)) = row.split_at_checked(2)
            && path.starts_with(' ')
            && !xy.trim().is_empty()
            && xy.bytes().all(|b| b" MADRCUT?!".contains(&b))
        {
            let path = path.trim_start();
            match xy {
                "??" => files.entry("untracked").or_default().push(path),
                "!!" => files.entry("ignored").or_default().push(path),
                _ => {
                    if !xy.starts_with(' ') {
                        files
                            .entry(if xy.starts_with('D') {
                                "staged deleted"
                            } else {
                                "staged"
                            })
                            .or_default()
                            .push(path);
                    }
                    if !xy.ends_with(' ') {
                        files
                            .entry(if xy.ends_with('D') {
                                "deleted"
                            } else {
                                "modified"
                            })
                            .or_default()
                            .push(path);
                    }
                }
            }
        } else if row.starts_with(char::is_whitespace) {
            let (kind, path) = if section == "untracked" {
                (section, line)
            } else if let Some((action, path)) = line.split_once(':') {
                let kind = match (action, section) {
                    ("deleted", "staged") => "staged deleted",
                    ("deleted", _) => "deleted",
                    _ => section,
                };
                (kind, path.trim())
            } else {
                (section, line)
            };
            files.entry(kind).or_default().push(path);
        } else {
            out.push(row);
        }
    }
    if let Some(name) = branch {
        let mut delta = Vec::new();
        if let Some(n) = ahead {
            delta.push(format!("+{n}"));
        }
        if let Some(n) = behind {
            delta.push(format!("-{n}"));
        }
        let suffix = if delta.is_empty() {
            String::new()
        } else {
            format!(" ({})", delta.join(" "))
        };
        out.lines.insert(0, format!("branch: {name}{suffix}"));
    }
    // A clean tree already has a complete one-line description. Avoid a
    // recovery notice that would cost more than the omitted Git boilerplate.
    if files.is_empty()
        && out.lines.len() == 2
        && out.lines[0].starts_with("branch: ")
        && out.lines[1] == "nothing to commit, working tree clean"
    {
        out.lines.pop();
        out.lines[0].push_str(" (clean)");
        out.omitted = 0;
    }
    for (kind, paths) in files {
        let take = if kind == "conflicts" {
            paths.len()
        } else {
            paths.len().min(c.max_fs_entries.min(8))
        };
        let mut parents = BTreeMap::<_, Vec<_>>::new();
        for &path in &paths[..take] {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            parents.entry(dir).or_default().push(name);
        }
        let mut shown = Vec::new();
        for (dir, names) in parents {
            if dir.is_empty() {
                shown.extend(names.into_iter().map(str::to_owned));
            } else if names.len() >= 3 {
                shown.push(format!("{dir}/{{{}}}", names.join(",")));
            } else {
                shown.extend(names.iter().map(|name| format!("{dir}/{name}")));
            }
        }
        let more = paths.len() - take;
        if more > 0 {
            shown.push(format!("(+{more})"));
            out.omitted += more;
        }
        out.push(format!("{kind} ({}): {}", paths.len(), shown.join(", ")));
    }
    out
}

fn generated(path: &str) -> Option<&'static str> {
    let file = path.rsplit('/').next()?;
    match file {
        "Cargo.lock" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lockb"
        | "bun.lock" | "poetry.lock" | "go.sum" => Some("lockfile"),
        _ if file.ends_with(".min.js") || file.ends_with(".snap") => Some("generated"),
        _ => None,
    }
}

fn changed(row: &str) -> bool {
    row.starts_with(['+', '-'])
}

// Select whole files first, then edits, then their nearest context. This
// prevents a large leading context block from consuming the edit budget.
pub(super) fn diff(text: &str, c: &CompactConfig) -> Output {
    let mut out = Output::default();
    let rows: Vec<_> = text.lines().collect();
    let mut starts: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| row.starts_with("diff --git ").then_some(i))
        .collect();
    starts.push(rows.len());
    if starts[0] > 0 {
        let preamble = rows[..starts[0]].join("\n");
        if preamble.starts_with("commit ") {
            out = log(&preamble, c);
        } else {
            for row in &rows[..starts[0]] {
                out.line(row, c.max_line_chars);
            }
        }
    }
    // A standalone stat or a show preamble can itself exceed the budget.
    if out.lines.len() > c.max_diff_lines {
        let limit = c.max_diff_lines.saturating_sub(1);
        out.window(limit.saturating_sub(1), limit.min(1));
    }
    let mut budget = c.max_diff_lines.saturating_sub(out.lines.len());
    if rows.len() > c.max_diff_lines {
        budget = budget.saturating_sub(1); // reserve the omission summary
    }
    let mut files = Vec::new();
    let mut edits = 0;
    for pair in starts.windows(2) {
        let block = &rows[pair[0]..pair[1]];
        let path = block[0]
            .rsplit_once(" b/")
            .map(|(_, p)| p)
            .unwrap_or(&block[0][11..]);
        let body = &block[1..];
        let pos = body
            .iter()
            .position(|r| r.starts_with("@@"))
            .unwrap_or(body.len());
        let (meta, hunks) = body.split_at(pos);
        let added = hunks.iter().filter(|r| r.starts_with('+')).count();
        let deleted = hunks.iter().filter(|r| r.starts_with('-')).count();
        if generated(path).is_none() {
            edits += added + deleted;
        }
        files.push((path, meta, hunks, added, deleted));
    }
    let headers = budget.min(files.len());
    budget -= headers;
    let mut context = budget.saturating_sub(edits);
    let mut omitted = 0;
    let mut affected = 0;
    for (idx, (path, meta, hunks, added, deleted)) in files.into_iter().enumerate() {
        let before = omitted;
        let kind = generated(path);
        if idx >= headers && !is_proof_or_critical(path) {
            omitted += 1;
        } else if let Some(label) = kind {
            out.push(format!("{path}: {label} (+{added} -{deleted} omitted)"));
        } else {
            out.push(format!("=== {path} (+{added} -{deleted})"));
        }
        for &row in meta {
            if is_proof_or_critical(row) {
                out.push(row);
            } else if kind.is_some()
                || row.starts_with("index ")
                || row.starts_with("--- ")
                || row.starts_with("+++ ")
            {
                out.omitted += 1;
            } else if idx < headers && context > 0 {
                out.push(row);
                context -= 1;
            } else {
                omitted += 1;
            }
        }
        let mut i = 0;
        while i < hunks.len() {
            let row = hunks[i];
            if is_proof_or_critical(row) {
                out.push(row);
            } else if kind.is_some() {
                out.omitted += 1;
            } else if changed(row) {
                if budget > 0 {
                    out.line(row, c.max_line_chars);
                    budget -= 1;
                } else {
                    omitted += 1;
                }
            } else if row.starts_with(' ') {
                let start = i;
                while i < hunks.len() && hunks[i].starts_with(' ') {
                    i += 1;
                }
                let after_edit = start > 0 && changed(hunks[start - 1]);
                let before_edit = i < hunks.len() && changed(hunks[i]);
                for (j, &line) in hunks[start..i].iter().enumerate() {
                    if is_proof_or_critical(line) {
                        out.push(line);
                    } else if context > 0
                        && (after_edit && j < c.max_diff_context
                            || before_edit && i - start - j <= c.max_diff_context)
                    {
                        out.line(line, c.max_line_chars);
                        context -= 1;
                    } else {
                        omitted += 1;
                    }
                }
                continue;
            } else if context > 0 {
                out.line(row, c.max_line_chars);
                context -= 1;
            } else {
                omitted += 1;
            }
            i += 1;
        }
        affected += usize::from(omitted > before);
    }
    if omitted > 0 {
        out.omitted += omitted;
        out.push(format!(
            "... (+{omitted} more diff lines across {affected} files)"
        ));
    }
    out
}

fn short_date(value: &str) -> String {
    chrono::DateTime::parse_from_str(value, "%a %b %e %T %Y %z")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| {
            value
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
}

pub(super) fn log(text: &str, c: &CompactConfig) -> Output {
    static COMMIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(commit )?([0-9a-fA-F]{7,64})(?: (.*))?$").unwrap());
    let mut rows = text.lines().peekable();
    let mut out = Output::default();
    let mut previous = None;
    let mut commits = 0usize;
    let mut older = 0usize;
    while let Some(row) = rows.next() {
        let Some(cap) = COMMIT.captures(row) else {
            out.push(row);
            continue;
        };
        let long = cap.get(1).is_some();
        let mut subject = if long {
            ""
        } else {
            cap.get(3).map_or("", |s| s.as_str())
        };
        let mut date = String::new();
        let mut author = None;
        let mut pinned = Vec::new();
        while let Some(&line) = rows.peek() {
            if COMMIT.is_match(line) {
                break;
            }
            rows.next();
            if let Some(name) = line.strip_prefix("Author:") {
                author = name.split_whitespace().next();
            } else if let Some(value) = line.strip_prefix("Date:") {
                date = short_date(value.trim());
            } else if long
                && subject.is_empty()
                && line.starts_with("    ")
                && !line.trim().is_empty()
            {
                subject = line.trim();
            } else if is_proof_or_critical(line) {
                pinned.push(line);
            } else {
                out.omitted += 1;
            }
        }
        commits += 1;
        if commits <= c.max_log_entries || is_proof_or_critical(subject) || !pinned.is_empty() {
            let mut details = Vec::new();
            if author != previous
                && let Some(name) = author
            {
                details.push(name);
            }
            previous = author;
            if !date.is_empty() {
                details.push(&date);
            }
            let suffix = if details.is_empty() {
                String::new()
            } else {
                format!(" ({})", details.join(", "))
            };
            out.line(
                &format!("{} {subject}{suffix}", &cap[2][..7]),
                c.max_line_chars,
            );
            out.lines.extend(pinned.into_iter().map(str::to_owned));
        } else {
            out.omitted += 1;
            older += 1;
        }
    }
    if older > 0 {
        out.push(format!("(+{older} older commits)"));
    }
    out
}

pub(super) fn action(text: &str, code: Option<i32>, c: &CompactConfig) -> Output {
    let mut out = Output::default();
    let mut failed = code.is_some_and(|v| v != 0);
    for row in text.lines() {
        let line = row.trim().strip_prefix("remote: ").unwrap_or(row.trim());
        if is_proof_or_critical(row) || line.contains("non-fast-forward") {
            failed = true;
            out.push(row);
        } else if [
            "Enumerating objects",
            "Counting objects",
            "Compressing objects",
            "Writing objects",
            "Receiving objects",
            "Resolving deltas",
            "Total ",
            "Delta compression",
            "Unpacking objects",
        ]
        .iter()
        .any(|p| line.starts_with(p))
            || line.is_empty()
        {
            out.omitted += 1;
        } else {
            out.push(row);
        }
    }
    if !failed && !out.lines.is_empty() {
        out.window(c.max_log_entries, 1);
        out.lines = vec![format!("ok: {}", out.lines.join(" | "))];
    } else if !failed && code == Some(0) {
        out.push("ok");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Family, compress, fixture};
    use super::*;

    #[test]
    fn status_keeps_xy_states_branch_and_conflicts() {
        let mut raw = String::from("## main...origin/main [ahead 2, behind 1]\n");
        for i in 0..240 {
            raw.push_str(&format!(" M src/controllers/handler_{i}.rs\n"));
        }
        raw.push_str("MM shared.rs\nD  removed.rs\n D gone.txt\n?? new.txt\nUU conflict.rs\n");
        fixture(
            Family::GitStatus,
            "git status -sb",
            &raw,
            0,
            75,
            &[
                "branch: main (+2 -1)",
                "modified (241)",
                "staged (1): shared.rs",
                "staged deleted (1): removed.rs",
                "deleted (1): gone.txt",
                "untracked (1): new.txt",
                "conflicts (1): conflict.rs",
                "(+233)",
            ],
        );
        let long = format!(
            "On branch feature\nYour branch is ahead of 'origin/feature' by 3 commits.\n\
            Changes to be committed:\n  (use \"git restore --staged ...\")\n\tnew file:   lib.rs\n\
            Changes not staged for commit:\n{}Untracked files:\n\tREADME.md\n",
            (0..220)
                .map(|i| format!("\tmodified:   src/api/{i}.rs\n"))
                .collect::<String>()
        );
        let display = fixture(
            Family::GitStatus,
            "git status",
            &long,
            0,
            75,
            &[
                "branch: feature (+3)",
                "staged (1): lib.rs",
                "modified (220): src/api/{",
                "untracked (1): README.md",
            ],
        );
        assert!(!display.contains("restore"));
    }

    #[test]
    fn generated_files_and_source_context_share_the_diff_budget() {
        let mut raw = String::from(
            "diff --git a/Cargo.lock b/Cargo.lock\nindex abc..def 100644\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,200 +1,200 @@\n",
        );
        for i in 0..200 {
            raw.push_str(&format!(
                "-name = \"component{i}\"\n+name = \"new-component{i}\"\n"
            ));
        }
        raw.push_str("diff --git a/src/main.rs b/src/main.rs\nindex 123..abc 100644\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1,6 +1,6 @@\n outer\n before\n-old\n+new\n after\n outer\n");
        let display = fixture(
            Family::GitDiff,
            "git diff --cached",
            &raw,
            0,
            85,
            &[
                "Cargo.lock: lockfile (+200 -200 omitted)",
                "=== src/main.rs (+1 -1)",
                " before\n-old\n+new\n after",
            ],
        );
        assert!(!display.contains("index ") && !display.contains("outer"));
        for path in [
            "package-lock.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lockb",
            "poetry.lock",
            "go.sum",
            "dist/app.min.js",
            "x.snap",
        ] {
            assert!(generated(path).is_some());
        }
        let cfg = CompactConfig {
            max_diff_lines: 5,
            ..Default::default()
        };
        let capped = compress(Family::GitLog, Some("git show HEAD"), &raw, None, &cfg);
        assert!(
            capped.display.contains("-old\n+new")
                && capped.display.contains("more diff lines across 1 files)")
        );
        assert_eq!(capped.display.lines().count(), cfg.max_diff_lines);
        let changes: String = (0..300)
            .map(|i| format!("+let name_{i} = directory();\n"))
            .collect();
        let large = format!(
            "diff --git a/src/lib.rs b/src/lib.rs\n@@ -0,0 +1,300 @@\n{changes}+EXECUTED hidden test\n+SKIP fixture\n"
        );
        let display = compress(Family::GitDiff, None, &large, None, &Default::default()).display;
        assert!(display.contains("=== src/lib.rs (+302 -0)"));
        assert!(display.contains("+EXECUTED hidden test\n+SKIP fixture"));
        assert!(display.contains("(+223 more diff lines across 1 files)"));
        assert_eq!(display.lines().count(), 82); // the two proofs are exempt
    }

    #[test]
    fn multiline_and_oneline_stat_log_keep_subjects_and_cap_commits() {
        let mut raw = String::new();
        let mut oneline = String::new();
        for i in 1..=100 {
            raw.push_str(&format!("commit {i:07x}{}\nAuthor: Sam Doe <sam@example.org>\nDate:   Fri Dec 18 12:34:56 2026 +0000\n\n    Update parser {i}\n\n    More detail\n    Signed-off-by: Sam Doe <sam@example.org>\n\n","0".repeat(33)));
            oneline.push_str(&format!("{i:07x} Update parser {i}\n src/parser.rs | 45 +++++++++++++++++++++-----\n 1 file changed, 40 insertions(+), 5 deletions(-)\n"));
        }
        let display = fixture(
            Family::GitLog,
            "git log",
            &raw,
            0,
            75,
            &[
                "0000001 Update parser 1 (Sam, 2026-12-18)",
                "0000002 Update parser 2 (2026-12-18)",
                "(+75 older commits)",
            ],
        );
        assert!(!display.contains("Signed-off"));
        fixture(
            Family::GitLog,
            "git log --oneline --stat",
            &oneline,
            0,
            75,
            &["0000019 Update parser 25", "(+75 older commits)"],
        );
    }

    #[test]
    fn progress_is_disposable_but_push_rejections_are_not() {
        let mut raw = String::new();
        for i in 0..=100 {
            raw.push_str(&format!(
                "Counting objects: {i}% ({i}/100)\nWriting objects: {i}% ({i}/100), 1.2 MiB\n"
            ));
        }
        raw.push_str("To git.example.org:org/app\n   abc1234..fed4321  main -> main\n");
        fixture(
            Family::Generic,
            "git push",
            &raw,
            0,
            80,
            &["ok: To git.example.org:org/app", "main -> main"],
        );
        let rejected =
            " ! [rejected] main -> main (non-fast-forward)\nerror: failed to push some refs";
        raw.push_str(rejected);
        for cmd in [
            "push", "pull", "fetch", "add", "commit", "branch", "stash", "worktree",
        ] {
            let result = compress(
                Family::Generic,
                Some(&format!("git {cmd}")),
                &raw,
                Some(1),
                &Default::default(),
            );
            assert!(result.display.contains(rejected) && !result.display.contains("ok:"));
        }
    }
}

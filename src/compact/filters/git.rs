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

fn numstat_path(row: &str) -> Option<&str> {
    let (added, rest) = row.split_once('\t')?;
    let (removed, path) = rest.split_once('\t')?;
    let count = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (!path.is_empty()
        && !path.contains('\t')
        && (count(added) && count(removed) || (added, removed) == ("-", "-")))
        .then_some(path)
}

fn numstat_dir(row: &str) -> Option<&str> {
    let path = numstat_path(row)?;
    if row.starts_with('-')
        || path.contains(['"', '\\'])
        || path.contains(" => ")
        || is_proof_or_critical(path)
    {
        return None;
    }
    Some(&path[..=path.rfind('/')?])
}

// Keep both numeric columns literal. Only factor a contiguous repeated
// directory, with an explicit scope and an unshortened first example.
fn numstat(rows: &[&str]) -> Output {
    let mut out = Output::default();
    for group in rows.chunk_by(|a, b| numstat_dir(a) == numstat_dir(b)) {
        let count = group.len() - 1;
        if count >= 2
            && let Some(dir) = numstat_dir(group[0])
        {
            let marker = format!("[paths: prepend \"{dir}\" to next {count} suffixes]");
            if marker.chars().count() + 1 < dir.chars().count() * count {
                out.push(group[0]);
                out.push(marker);
                for row in &group[1..] {
                    let (columns, path) = row.rsplit_once('\t').unwrap();
                    out.push(format!("{columns}\t{}", &path[dir.len()..]));
                }
                continue;
            }
        }
        out.lines.extend(group.iter().map(|&row| row.to_owned()));
    }
    out
}

// A pipe supplies no argv. The patch window must never clip a statistic,
// a --check location or the offending source line (including its whitespace).
fn preamble(rows: &[&str], c: &CompactConfig) -> Output {
    let mut out = Output::default();
    let Some(start) = rows.iter().position(|row| !row.is_empty()) else {
        out.lines.resize(rows.len(), String::new());
        return out;
    };
    let end = rows.iter().rposition(|row| !row.is_empty()).unwrap() + 1;
    let body = &rows[start..end];
    if let Some(hash) = body[0].strip_prefix("commit ")
        && (7..=64).contains(&hash.len())
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && body
            .get(1)
            .is_some_and(|r| r.starts_with("Author: ") || r.starts_with("Merge: "))
        && !body
            .iter()
            .any(|row| row.contains(" | ") || numstat_path(row).is_some())
    {
        out = log(&body.join("\n"), c);
        if out.lines.len() > c.max_diff_lines {
            let limit = c.max_diff_lines.saturating_sub(1);
            out.window(limit.saturating_sub(1), limit.min(1));
        }
        return out;
    }

    // Share the existing, totals-checked Git formatter for complete stats.
    if body.iter().any(|row| row.contains(" | "))
        && let Some(stat) =
            super::Family::GitDiff.structured(&body.join("\n"), crate::compact::Profile::current())
    {
        out.lines.resize(start, String::new());
        out.lines.extend(stat.lines().map(str::to_owned));
        out.lines
            .resize(out.lines.len() + rows.len() - end, String::new());
        return out;
    }

    if body.iter().any(|row| row.contains('\t'))
        && body
            .iter()
            .all(|row| numstat_path(row).is_some() || is_proof_or_critical(row))
    {
        return numstat(rows);
    }
    out.lines.extend(rows.iter().map(|&row| row.to_owned()));
    out
}

// Git does not necessarily quote spaces. Splitting at the last " b/" can
// turn "folder b/file" into "file". Only abbreviate an identical pair.
fn same_path(header: &str) -> Option<&str> {
    let pair = header.strip_prefix("diff --git a/")?;
    let (old, new) = pair.split_at_checked(pair.len().checked_sub(3)? / 2)?;
    (!old.is_empty() && new.strip_prefix(" b/") == Some(old)).then_some(old)
}

fn hunk(row: &str) -> bool {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^@@ -[0-9]+(?:,[0-9]+)? \+[0-9]+(?:,[0-9]+)? @@(?: |$)").unwrap()
    });
    row.starts_with("@@ ") && HEADER.is_match(row)
}

// Select-Object -First can stop before either side of the last hunk ends.
// Qualify the visible counts instead of claiming a complete file total.
fn partial_hunk(hunks: &[&str]) -> bool {
    let Some(i) = hunks.iter().rposition(|row| hunk(row)) else {
        return false;
    };
    let mut ranges = hunks[i].split_ascii_whitespace().skip(1);
    let body = &hunks[i + 1..];
    ['-', '+'].into_iter().any(|sign| {
        let range = ranges.next().unwrap();
        let expected = range.split_once(',').map_or("1", |(_, n)| n);
        expected.parse::<usize>().ok()
            != Some(
                body.iter()
                    .filter(|line| line.starts_with([' ', sign]))
                    .count(),
            )
    })
}

fn metadata(row: &str) -> bool {
    ["rename ", "copy ", "Binary files ", "GIT binary patch"]
        .iter()
        .any(|prefix| row.starts_with(prefix))
}

// Preserve the differing portion when a replacement has a very long
// identical prefix. A head-only clip would render both sides alike.
fn edit(out: &mut Output, body: &[&str], i: usize, width: usize) {
    let row = body[i];
    let pair = if row.starts_with('-') {
        body.get(i + 1).and_then(|next| next.strip_prefix('+'))
    } else {
        i.checked_sub(1).and_then(|j| body[j].strip_prefix('-'))
    };
    if row.chars().nth(width).is_some()
        && let Some(other) = pair
    {
        let shared = row[1..]
            .chars()
            .zip(other.chars())
            .take_while(|(a, b)| a == b)
            .count();
        if shared > width / 2 {
            let suffix = row[1..]
                .chars()
                .skip(shared - width / 4)
                .collect::<String>();
            out.clipped = true;
            out.line(&format!("{}...{suffix}", &row[..1]), width);
            return;
        }
    }
    out.line(row, width);
}

// Return the number of edit slots used and the number of suppressed source lines.
fn render_edits(
    out: &mut Output,
    body: &[&str],
    limit: usize,
    context: &mut usize,
    c: &CompactConfig,
) -> (usize, usize) {
    let mut omitted = 0;
    let mut slots = limit;
    let mut reserve = if slots < body.len() {
        body.iter()
            .filter(|r| r.starts_with('+') && !is_proof_or_critical(r))
            .take(slots.div_ceil(2))
            .count()
    } else {
        0
    };
    let context_only = !body.iter().any(|line| changed(line));
    for (i, &row) in body.iter().enumerate() {
        if is_proof_or_critical(row) {
            out.push(row);
        } else if changed(row) {
            if row.starts_with('+') {
                reserve = reserve.saturating_sub(1);
            }
            if slots > reserve {
                edit(out, body, i, c.max_line_chars);
                slots -= 1;
            } else {
                omitted += 1;
            }
        } else if row.starts_with("\\ ") {
            out.push(row);
        } else if *context > 0
            && (!row.starts_with(' ')
                || context_only && i < c.max_diff_context
                || body[i.saturating_sub(c.max_diff_context)..i]
                    .iter()
                    .any(|r| changed(r))
                || body[i + 1..]
                    .iter()
                    .take(c.max_diff_context)
                    .any(|r| changed(r)))
        {
            out.line(row, c.max_line_chars);
            *context -= 1;
        } else {
            omitted += 1;
        }
    }
    (limit - slots, omitted)
}

// Select whole files first, then located edits, then their nearest context.
// A partial first hunk has no inferred filename or file-wide statistics.
pub(super) fn diff(text: &str, c: &CompactConfig) -> Output {
    let rows: Vec<_> = text.lines().collect();
    let mut files = Vec::new();
    let mut out = Output::default();
    let mut edits = 0;
    let mut locations = 0;
    let mut headers = 0;
    let mut metadata_lines = 0;
    for block in rows.chunk_by(|_, next| !next.starts_with("diff --git ")) {
        let (header, body) = if block[0].starts_with("diff --git ") {
            headers += 1;
            (Some(block[0]), &block[1..])
        } else {
            (None, block)
        };
        let pos = body.iter().position(|r| hunk(r)).unwrap_or(body.len());
        let (mut meta, hunks) = body.split_at(pos);
        if header.is_none() {
            out = preamble(meta, c);
            if hunks.is_empty() {
                continue;
            }
            meta = &[];
        }
        metadata_lines += meta.iter().filter(|row| metadata(row)).count();
        let path = header.and_then(same_path);
        let kind = path.and_then(generated);
        let count = |sign: char| {
            hunks
                .iter()
                .filter(|r| r.starts_with(sign) && (kind.is_none() || !is_proof_or_critical(r)))
                .count()
        };
        let (added, deleted) = (count('+'), count('-'));
        let kind = kind.filter(|_| added + deleted > 0);
        if kind.is_none() {
            edits += added + deleted;
            locations += hunks.iter().filter(|r| hunk(r)).count();
        }
        files.push((header, path, meta, hunks, kind, added, deleted));
    }
    let mut budget = c
        .max_diff_lines
        .saturating_sub(out.lines.len() + metadata_lines);
    if rows.len() > c.max_diff_lines {
        budget = budget.saturating_sub(1);
    }
    headers = budget.min(headers);
    budget -= headers;
    let mut context = budget.saturating_sub(edits + locations);
    let crowded = edits > budget;
    let desired_edits = if crowded {
        edits.min(2 * locations)
    } else {
        edits
    };
    let mut merge_locations = (locations + desired_edits).saturating_sub(budget);
    let mut omitted = 0;
    let mut affected = 0;
    for (header, path, meta, hunks, kind, added, deleted) in files {
        let before = omitted;
        let mut inline = false;
        if let Some(header) = header {
            if headers == 0
                && !is_proof_or_critical(header)
                && !meta.iter().any(|r| metadata(r) || is_proof_or_critical(r))
                && !hunks.iter().any(|r| is_proof_or_critical(r))
            {
                omitted += 1 + meta.len() + hunks.len();
                affected += 1;
                continue;
            }
            headers = headers.saturating_sub(1);
            if let (Some(label), Some(path)) = (kind, path) {
                out.push(format!("{path}: {label} (+{added} -{deleted} omitted)"));
            } else if let Some(path) = path
                && added + deleted > 0
            {
                let mut title = format!("=== {path} (+{added} -{deleted})");
                if partial_hunk(hunks) {
                    title.push_str(" [partial]");
                }
                // A very tight budget can still fit a complete edit pair.
                if merge_locations > 0 {
                    title.push(' ');
                    title.push_str(hunks[0]);
                    inline = true;
                    merge_locations -= 1;
                }
                out.push(title);
            } else {
                out.push(header);
            }
        }
        for &row in meta {
            if metadata(row) || is_proof_or_critical(row) {
                out.push(row);
            } else if !hunks.is_empty()
                && (row.starts_with("index ")
                    || path.is_some_and(|p| {
                        let row = row.trim_end_matches('\t');
                        row.strip_prefix("--- a/") == Some(p)
                            || row.strip_prefix("+++ b/") == Some(p)
                    })
                    || matches!(row, "--- /dev/null" | "+++ /dev/null"))
            {
                out.omitted += 1;
            } else if context > 0 {
                out.push(row);
                context -= 1;
            } else {
                omitted += 1;
            }
        }
        for chunk in hunks.chunk_by(|_, next| !hunk(next)) {
            let (location, body) = chunk.split_first().unwrap();
            // A large replacement begins with all the deletions. Share the
            // space between hunks, then reserve some of each for additions.
            let slots = if crowded && kind.is_none() {
                let share = budget.div_ceil(locations);
                locations -= 1;
                share.saturating_sub(1).max(2)
            } else {
                budget
            };
            if inline {
                inline = false;
            } else if kind.is_none() && budget > 0 {
                out.push(*location);
                budget -= 1;
            } else if chunk.iter().any(|r| is_proof_or_critical(r)) {
                out.push(*location);
            } else if kind.is_some() {
                out.omitted += chunk.len();
                continue;
            } else {
                omitted += chunk.len();
                continue;
            }
            if kind.is_some() {
                for &row in body {
                    if is_proof_or_critical(row) {
                        out.push(row);
                    } else {
                        out.omitted += 1;
                    }
                }
            } else {
                let (used, skipped) =
                    render_edits(&mut out, body, slots.min(budget), &mut context, c);
                budget -= used;
                omitted += skipped;
            }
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
    fn diff_stats_keep_exact_counts_paths_and_diagnostics_without_a_hint() {
        let path = format!("backend/{}数据.rs", "长路径/".repeat(50));
        let check = format!("\r\n{path}:12: trailing whitespace.\r\n+new  \r\n\r\n");
        let ordinary = format!("\r\n123456789\t3\t{path}\r\n-\t-\t图.png\r\n\r\n");
        for raw in [
            "",
            "\r\n\r\n",
            &check,
            &ordinary,
            &format!("\nplain {path}\n\n"),
        ] {
            let result = compress(Family::GitDiff, None, raw, None, &Default::default());
            assert_eq!(result.display, raw);
            assert!(!result.truncated);
        }

        let rows = (0..100)
            .map(|i| format!("{i}\t17\tbackend/module{i}.rs\r\n"))
            .collect::<String>();
        let raw = format!(
            "71\t29\t{path}\r\n{rows}-\t-\t图.png\r\n4\t3\tbackend/{{a => b}}.rs\r\nwarning: diagnostic\r\n3\t1\tlast.rs\r\n\r\n"
        );
        let result = compress(Family::GitDiff, None, &raw, None, &Default::default());
        assert!(result.applied && !result.truncated && result.display.contains(&path));
        assert_eq!(result.omitted_lines, 0);
        let mut expanded = result.display.lines();
        assert_eq!(expanded.next(), Some(format!("71\t29\t{path}").as_str()));
        assert_eq!(expanded.next(), Some("0\t17\tbackend/module0.rs"));
        assert_eq!(
            expanded.next(),
            Some("[paths: prepend \"backend/\" to next 99 suffixes]")
        );
        for i in 1..100 {
            assert_eq!(
                expanded.next(),
                Some(format!("{i}\t17\tmodule{i}.rs").as_str())
            );
        }
        assert!(result.display.ends_with(
            "-\t-\t图.png\n4\t3\tbackend/{a => b}.rs\nwarning: diagnostic\n3\t1\tlast.rs\n\n"
        ));
        assert_eq!(
            result,
            compress(
                Family::GitDiff,
                Some("git diff --numstat -- backend"),
                &raw,
                Some(0),
                &Default::default()
            )
        );

        let stat = format!(
            "\n{} image.bin | Bin 120 -> 180 bytes\n 101 files changed, 20000 insertions(+)\n\n",
            format!(" {path} | 200 {}\n", "+".repeat(40)).repeat(100)
        );
        let result = compress(Family::GitDiff, None, &stat, None, &Default::default());
        assert!(result.applied && !result.truncated);
        assert!(result.display.contains(&path));
        assert_eq!(result.display.matches(" | 200 +*40").count(), 100);
        assert!(result.display.ends_with(
            " image.bin | Bin 120 -> 180 bytes\n 101 files changed, 20000 insertions(+)\n\n"
        ));
    }

    #[test]
    fn diff_retains_hunk_locations_and_never_invents_empty_changes() {
        let raw = format!(
            "diff --git a/before b/after.snap\nsimilarity index 100%\nrename from before\nrename to after.snap\ndiff --git a/图.bin b/图.bin\nindex abc..def\nBinary files a/图.bin and b/图.bin differ\ndiff --git a/src/file.rs b/src/file.rs\nindex abc..def 100644\n--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@ first\n-old\n+new\n@@ -8,5 +8,5 @@ second\n{}-before\n+after\n@@ -20,8 +20,8 @@ cut\n context\n",
            " nearby context\n".repeat(4)
        );
        let display = fixture(
            Family::GitDiff,
            "git diff --unified=2 --no-ext-diff -- src",
            &raw,
            0,
            1,
            &[
                "rename from before\nrename to after.snap",
                "Binary files a/图.bin and b/图.bin differ",
                "@@ -1 +1 @@ first\n-old\n+new",
                "@@ -8,5 +8,5 @@ second",
                "-before\n+after",
                "@@ -20,8 +20,8 @@ cut",
            ],
        );
        assert!(!display.contains("+0 -0") && display.contains("[partial]"));
        let cut = "diff --git a/a.rs b/a.rs\r\nindex 123..abc 100644\r\n--- a/a.rs\r\n+++ b/a.rs\r\n@@ -7,6 +7,6 @@ f\r\n context\r\n";
        let display = compress(Family::GitDiff, None, cut, None, &Default::default()).display;
        assert!(display.contains("@@ -7,6 +7,6 @@ f") && !display.contains("+0 -0"));

        let crowded = format!(
            "diff --git a/f b/f\n@@ -1,100 +1,100 @@\n{}{}@@ -105 +105 @@ critical\n-old\n+fatal: still visible\n",
            "-before\n".repeat(100),
            "+after\n".repeat(100)
        );
        let display = compress(Family::GitDiff, None, &crowded, None, &Default::default()).display;
        assert!(
            display.contains("@@ -1,100 +1,100 @@") && display.contains("@@ -105 +105 @@ critical")
        );
        assert!(display.contains("-before") && display.contains("+after"));
        assert!(display.contains("-old\n+fatal: still visible"));
    }

    #[test]
    fn diff_disambiguates_embedded_b_prefixes_and_shows_the_actual_replacement() {
        let prefix = "共享".repeat(130);
        let raw = format!(
            "diff --git a/folder b/文件 b/folder b/文件\r\n--- a/folder b/文件\t\r\n+++ b/folder b/文件\t\r\n@@ -5 +5 @@\r\n-{prefix}old_value\r\n+{prefix}new_value\r\n"
        );
        let result = compress(Family::GitDiff, None, &raw, None, &Default::default());
        assert!(result.display.contains("=== folder b/文件 (+1 -1)"));
        assert!(result.display.contains("old_value\n+") && result.display.contains("new_value"));
        assert!(result.truncated && result.omitted_lines == 2);
        assert!(
            result
                .display
                .lines()
                .all(|line| line.chars().count() <= 160)
        );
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

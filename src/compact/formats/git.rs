use super::{Family, Kind, Profile};

pub(super) fn display(family: Family, raw: &str, profile: Profile) -> Option<String> {
    if profile == Profile::Full || raw.len() > crate::compact::reducer::BLOCK_BYTES {
        return None;
    }
    let normalized;
    let input = if raw.contains('\r') {
        if !raw
            .split_inclusive('\n')
            .all(|line| !line.ends_with('\n') || line.ends_with("\r\n"))
        {
            return None;
        }
        normalized = raw.replace("\r\n", "\n");
        &normalized
    } else {
        raw
    };
    let result = match family {
        Family::GitStatus if input.lines().any(|line| line.starts_with("[paths:")) => None,
        Family::GitStatus if !input.lines().any(tracked_header) && human(input) => {
            group_after_first(input, short_path)
        }
        _ if profile == Profile::Safe => None,
        Family::GitStatus => status(input),
        Family::GitDiff => diff(input, |line| family.kind(line) == Kind::Ordinary),
        Family::GitLog => log(input),
        _ => None,
    }?;
    if input.len() == raw.len() {
        Some(result)
    } else {
        smaller(raw, result.replace('\n', "\r\n"))
    }
}

fn human(raw: &str) -> bool {
    raw.len() <= crate::compact::reducer::BLOCK_BYTES
        && !raw
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
}

fn smaller(raw: &str, candidate: String) -> Option<String> {
    (candidate.len() < raw.len() && candidate.chars().count() < raw.chars().count())
        .then_some(candidate)
}

fn content(line: &str) -> &str {
    line.strip_suffix('\n').unwrap_or(line)
}

fn tracked_header(line: &str) -> bool {
    matches!(
        line,
        "Changes to be committed:" | "Changes not staged for commit:" | "Unmerged paths:"
    )
}

type PathField = fn(&str) -> Option<(usize, &str)>;

fn plain_path(path: &str) -> bool {
    !path.is_empty() && !path.contains(['"', '\\', '\t', ':']) && !path.contains(" -> ")
}

fn short_path(line: &str) -> Option<(usize, &str)> {
    let line = content(line);
    let columns = line.as_bytes().get(..3)?;
    if columns[2] != b' '
        || !matches!(
            &columns[..2],
            b"??"
                | b"!!"
                | b"AU"
                | b"UD"
                | b"UA"
                | b"DU"
                | b"UU"
                | b"DD"
                | b"AA"
                | [b' ', b'M' | b'A' | b'D' | b'T' | b'm' | b'?']
                | [b'M' | b'A' | b'T', b' ' | b'M' | b'T' | b'D' | b'm' | b'?']
                | [b'D', b' ']
        )
    {
        return None;
    }
    let path = &line[3..];
    plain_path(path).then_some((3, path))
}

fn labeled_path(line: &str) -> Option<(usize, &str)> {
    let (label, path) = content(line).split_once(' ')?;
    (matches!(label, "M" | "A" | "D" | "T" | "UU") && plain_path(path))
        .then_some((label.len() + 1, path))
}

fn stat_path(line: &str) -> Option<(usize, &str)> {
    let (path, _) = line.strip_prefix(' ')?.split_once(" | ")?;
    (plain_path(path) && !path.contains("=>")).then_some((1, path))
}

fn common_directory<'text>(lines: &[&'text str], field: PathField) -> Option<&'text str> {
    let (_, first) = field(lines.first()?)?;
    let (_, second) = field(lines.get(1)?)?;
    let shared = first
        .bytes()
        .zip(second.bytes())
        .take_while(|(left, right)| left == right)
        .count();
    first.as_bytes()[..shared]
        .iter()
        .rposition(|byte| *byte == b'/')
        .map(|separator| &first[..=separator])
}

fn group_after_first(raw: &str, field: PathField) -> Option<String> {
    let mut start = 0;
    for line in raw.split_inclusive('\n') {
        start += line.len();
        if field(line).is_some() {
            break;
        }
    }
    let grouped = group_paths(&raw[start..], field)?;
    Some(format!("{}{grouped}", &raw[..start]))
}

pub(super) fn status(raw: &str) -> Option<String> {
    if !human(raw) {
        return None;
    }
    if raw.lines().any(tracked_header) {
        let mut result = String::with_capacity(raw.len());
        let mut tracked = false;
        let mut section = String::new();
        for line in raw.split_inclusive('\n') {
            let text = content(line);
            if !text.starts_with(char::is_whitespace) && !text.is_empty() {
                tracked = tracked_header(text);
            }
            let replacement = tracked
                .then(|| {
                    [
                        ("\tmodified:   ", "M "),
                        ("\tnew file:   ", "A "),
                        ("\tdeleted:    ", "D "),
                        ("\trenamed:    ", "R "),
                        ("\ttypechange: ", "T "),
                        ("\tboth modified:   ", "UU "),
                    ]
                    .into_iter()
                    .find_map(|(label, short)| {
                        let path = text.strip_prefix(label)?;
                        (!path.is_empty()).then_some((short, path))
                    })
                })
                .flatten();
            if let Some((short, path)) = replacement {
                section.push_str(short);
                section.push_str(path);
                if line.ends_with('\n') {
                    section.push('\n');
                }
            } else {
                append_section(&mut result, &section);
                section.clear();
                result.push_str(line);
            }
        }
        append_section(&mut result, &section);
        return smaller(raw, result);
    }
    group_paths(raw, short_path)
}

fn append_section(result: &mut String, section: &str) {
    let mut lines = section.split_inclusive('\n');
    let Some(first) = lines.next() else { return };
    result.push_str(first);
    if let Some(last) = lines.next_back() {
        let middle = &section[first.len()..section.len() - last.len()];
        result.push_str(
            group_paths(middle, labeled_path)
                .as_deref()
                .unwrap_or(middle),
        );
        result.push_str(last);
    }
}

fn group_paths(raw: &str, field: PathField) -> Option<String> {
    if !raw.contains('/') {
        return None;
    }
    let lines: Vec<_> = raw.split_inclusive('\n').collect();
    let grouped = grouped_paths(&lines, field, false);
    let nested = grouped_paths(&lines, field, true);
    smaller(raw, smaller(&grouped, nested).unwrap_or(grouped))
}

fn grouped_paths(lines: &[&str], field: PathField, prefer_deeper: bool) -> String {
    let mut result = String::new();
    let mut position = 0;
    while position < lines.len() {
        let Some(prefix) = common_directory(&lines[position..], field) else {
            result.push_str(lines[position]);
            position += 1;
            continue;
        };
        let mut end = position + 1;
        while end < lines.len()
            && field(lines[end]).is_some_and(|(_, path)| path.starts_with(prefix))
        {
            if prefer_deeper
                && common_directory(&lines[end..], field)
                    .is_some_and(|next| next.len() > prefix.len())
            {
                break;
            }
            end += 1;
        }
        let count = end - position;
        let marker = format!("[paths: prepend \"{prefix}\" to next {count} suffixes]\n");
        if marker.len() < count * prefix.len()
            && marker.chars().count() < count * prefix.chars().count()
        {
            result.push_str(&marker);
            for line in &lines[position..end] {
                let (start, _) = field(line).unwrap();
                result.push_str(&line[..start]);
                result.push_str(&line[start + prefix.len()..]);
            }
        } else {
            for line in &lines[position..end] {
                result.push_str(line);
            }
        }
        position = end;
    }
    result
}

fn evidence(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    !line.is_ascii()
        || [
            "warn",
            "err",
            "fail",
            "panic",
            "fatal",
            "skip",
            "executed",
            "exit",
            "timeout",
            "timed out",
            "cancel",
            "passed",
            "diagnostic",
            "proof",
        ]
        .iter()
        .any(|word| lower.contains(word))
}

fn hunk_range(range: &str, sign: char) -> Option<(usize, usize)> {
    let range = range.strip_prefix(sign)?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    if start.is_empty()
        || count.is_empty()
        || !start.bytes().all(|byte| byte.is_ascii_digit())
        || !count.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let start = start.parse::<usize>().ok()?;
    let count = count.parse::<usize>().ok()?;
    if start == 0 && count != 0 {
        return None;
    }
    start.checked_add(count)?;
    Some((start, count))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileChange {
    Modified,
    Added,
    Deleted,
}

fn hunk_counts(line: &str, change: FileChange) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let (ranges, anchor) = rest.split_once(" @@")?;
    if !anchor.is_empty() && !anchor.starts_with(' ') {
        return None;
    }
    let (old, new) = ranges.split_once(' ')?;
    let (old_start, old_count) = hunk_range(old, '-')?;
    let (new_start, new_count) = hunk_range(new, '+')?;
    match change {
        FileChange::Added if old != "-0,0" || new_start != 1 || new_count == 0 => return None,
        FileChange::Deleted if new != "+0,0" || old_start != 1 || old_count == 0 => return None,
        _ => {}
    }
    Some((old_count, new_count))
}

fn mode(text: &str, regular_only: bool) -> bool {
    matches!(text, "100644" | "100755") || !regular_only && matches!(text, "120000" | "160000")
}

fn index_line(line: &str, change: FileChange, uses_null: bool, declared_mode: bool) -> bool {
    let Some(index) = line.strip_prefix("index ") else {
        return false;
    };
    let hashes = match index.split_once(' ') {
        Some((hashes, permissions)) => {
            if uses_null && declared_mode || !mode(permissions, uses_null) {
                return false;
            }
            hashes
        }
        None => index,
    };
    let Some((old, new)) = hashes.split_once("..") else {
        return false;
    };
    if ![old, new].iter().all(|hash| {
        (4..=64).contains(&hash.len()) && hash.bytes().all(|digit| digit.is_ascii_hexdigit())
    }) {
        return false;
    }
    if !uses_null {
        return true;
    }
    let old_zero = old.bytes().all(|digit| digit == b'0');
    let new_zero = new.bytes().all(|digit| digit == b'0');
    old_zero == (change == FileChange::Added) && new_zero == (change == FileChange::Deleted)
}

fn patch_metadata(lines: &[&str], uses_null: bool) -> Option<FileChange> {
    let (modes, index) = match lines.split_last() {
        Some((last, modes)) if last.starts_with("index ") => (modes, Some(content(last))),
        _ => (lines, None),
    };
    let change = match modes {
        [] => FileChange::Modified,
        [line] => match content(line) {
            "new file mode 100644" | "new file mode 100755" => FileChange::Added,
            "deleted file mode 100644" | "deleted file mode 100755" => FileChange::Deleted,
            _ => return None,
        },
        [old, new] => {
            let old = content(old).strip_prefix("old mode ")?;
            let new = content(new).strip_prefix("new mode ")?;
            if !mode(old, uses_null) || !mode(new, uses_null) || uses_null && old == new {
                return None;
            }
            FileChange::Modified
        }
        _ => return None,
    };
    if index.is_some_and(|line| !index_line(line, change, uses_null, !modes.is_empty())) {
        return None;
    }
    Some(change)
}

fn patch_warning(line: &str) -> bool {
    line.strip_prefix("warning: ")
        .is_some_and(|message| !message.trim().is_empty())
}

fn patch(raw: &str, ordinary: impl Fn(&str) -> bool) -> Option<String> {
    let lines: Vec<_> = raw.split_inclusive('\n').collect();
    let uses_null = lines
        .iter()
        .any(|line| line.starts_with("new file mode ") || line.starts_with("deleted file mode "));
    let mut body = String::from("[compact diff: not a patch]\n");
    let mut shared = if uses_null {
        String::from("[compact diff: not a patch, a=b; new/deleted use /dev/null]\n")
    } else {
        String::from("[compact diff: not a patch, a=b file headers]\n")
    };
    let mut position = 0;
    while position < lines.len() {
        if patch_warning(lines[position]) {
            body.push_str(lines[position]);
            shared.push_str(lines[position]);
            position += 1;
            continue;
        }
        let framing = content(lines[position]).strip_prefix("diff --git a/")?;
        let (old_path, new_path) = framing.split_once(" b/")?;
        if old_path != new_path
            || old_path.is_empty()
            || old_path.trim() != old_path
            || old_path.contains(['"', '\\', '\t'])
            || uses_null
                && (old_path.as_bytes().get(1) == Some(&b':')
                    || old_path.split('/').any(|part| {
                        matches!(part, "" | "." | "..") || part.eq_ignore_ascii_case(".git")
                    }))
        {
            return None;
        }
        position += 1;
        let metadata = position;
        position += lines[position..]
            .iter()
            .take(4)
            .position(|line| line.starts_with("--- "))?;
        let change = patch_metadata(&lines[metadata..position], uses_null)?;
        let old_header = content(lines.get(position)?);
        let new_header = content(lines.get(position + 1)?);
        let old_matches = old_header.strip_prefix("--- a/") == Some(old_path);
        let new_matches = new_header.strip_prefix("+++ b/") == Some(new_path);
        let valid = match change {
            FileChange::Added => old_header == "--- /dev/null" && new_matches,
            FileChange::Deleted => old_matches && new_header == "+++ /dev/null",
            FileChange::Modified => old_matches && new_matches,
        };
        if !valid {
            return None;
        }
        shared.push_str(&format!("[a=b] {old_path}\n"));
        for line in &lines[metadata..position] {
            shared.push_str(line);
            body.push_str(line);
        }
        body.push_str(lines[position]);
        body.push_str(lines[position + 1]);
        position += 2;
        let hunk_start = body.len();
        while position < lines.len() && lines[position].starts_with("@@ ") {
            let (mut old_remaining, mut new_remaining) =
                hunk_counts(content(lines[position]), change)?;
            let mut changed = false;
            let mut no_newline = false;
            body.push_str(lines[position]);
            position += 1;
            while old_remaining != 0 || new_remaining != 0 {
                let line = *lines.get(position)?;
                match line.as_bytes().first()? {
                    b' ' => {
                        old_remaining = old_remaining.checked_sub(1)?;
                        new_remaining = new_remaining.checked_sub(1)?;
                        let foldable =
                            !uses_null && ordinary(content(line)) && !evidence(content(line));
                        let mut end = position + 1;
                        while foldable
                            && end < lines.len()
                            && lines[end] == line
                            && end - position <= old_remaining.min(new_remaining)
                        {
                            end += 1;
                        }
                        let repeated = end - position;
                        if repeated > 2 {
                            let candidate = format!(
                                "{line}[{} identical context lines omitted here]\n{line}",
                                repeated - 2
                            );
                            if candidate.len() < line.len() * repeated
                                && candidate.chars().count() < line.chars().count() * repeated
                            {
                                body.push_str(&candidate);
                                old_remaining -= repeated - 1;
                                new_remaining -= repeated - 1;
                                position = end;
                                continue;
                            }
                        }
                        if repeated > 1 {
                            for context in &lines[position..end - 1] {
                                body.push_str(context);
                            }
                            old_remaining -= repeated - 1;
                            new_remaining -= repeated - 1;
                            position = end - 1;
                        }
                    }
                    b'-' => {
                        changed = true;
                        old_remaining = old_remaining.checked_sub(1)?;
                    }
                    b'+' => {
                        changed = true;
                        new_remaining = new_remaining.checked_sub(1)?;
                    }
                    _ => return None,
                }
                body.push_str(line);
                position += 1;
                if lines
                    .get(position)
                    .is_some_and(|line| content(line) == "\\ No newline at end of file")
                {
                    if uses_null
                        && ((line.starts_with([' ', '-']) && old_remaining != 0)
                            || (line.starts_with([' ', '+']) && new_remaining != 0))
                    {
                        return None;
                    }
                    no_newline = true;
                    body.push_str(lines[position]);
                    position += 1;
                }
            }
            if !changed {
                return None;
            }
            if change != FileChange::Modified || uses_null && no_newline {
                break;
            }
        }
        if body.len() == hunk_start {
            return None;
        }
        shared.push_str(&body[hunk_start..]);
    }
    if uses_null {
        smaller(raw, shared)
    } else {
        smaller(raw, smaller(&body, shared).unwrap_or(body))
    }
}

fn stat_totals(summary: &str) -> Option<(usize, usize)> {
    let mut fields = summary.strip_prefix(' ')?.split(", ");
    let (count, label) = fields.next()?.split_once(' ')?;
    if !count.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let files = count.parse::<usize>().ok()?;
    if !matches!((files, label), (1, "file changed") | (2.., "files changed")) {
        return None;
    }
    let mut changes = 0usize;
    let mut kinds = [
        ["insertion(+)", "insertions(+)"],
        ["deletion(-)", "deletions(-)"],
    ]
    .into_iter();
    for field in fields {
        let (count, label) = field.split_once(' ')?;
        let amount = count.parse::<usize>().ok()?;
        if !count.bytes().all(|byte| byte.is_ascii_digit())
            || !kinds.any(|labels| labels[usize::from(amount != 1)] == label)
        {
            return None;
        }
        changes = changes.checked_add(amount)?;
    }
    Some((files, changes))
}

fn stat_row(line: &str) -> Option<(&str, &str, &str)> {
    let (path, numbers) = content(line).strip_prefix(' ')?.split_once(" | ")?;
    if path.is_empty()
        || path.starts_with(char::is_whitespace)
        || path.contains(['\t', '"', '\\', ':', '|'])
    {
        return None;
    }
    let numbers = numbers.trim_start_matches(' ');
    if let Some(binary) = numbers.strip_prefix("Bin ") {
        let (old, new) = binary.strip_suffix(" bytes")?.split_once(" -> ")?;
        for size in [old, new] {
            if !size.bytes().all(|digit| digit.is_ascii_digit()) || size.parse::<usize>().is_err() {
                return None;
            }
        }
        return Some((path, numbers, ""));
    }
    if numbers == "0" {
        return Some((path, numbers, ""));
    }
    let (total, bars) = numbers.split_once(' ')?;
    let bars = bars.trim_start_matches(' ');
    if total.is_empty()
        || !total.bytes().all(|byte| byte.is_ascii_digit())
        || bars.is_empty()
        || !bars.bytes().all(|byte| matches!(byte, b'+' | b'-'))
        || bars.contains("-+")
    {
        return None;
    }
    Some((path, total, bars))
}

fn counted_bars(line: &str, bars: &str) -> String {
    let plus = bars.bytes().take_while(|byte| *byte == b'+').count();
    let minus = bars.len() - plus;
    let mut result = line[..content(line).len() - bars.len()].to_owned();
    if plus != 0 {
        result.push_str(&format!("+*{plus}"));
    }
    if minus != 0 {
        if plus != 0 {
            result.push(' ');
        }
        result.push_str(&format!("-*{minus}"));
    }
    result.push('\n');
    result
}

fn diffstat(raw: &str) -> Option<String> {
    let mut lines = raw.split_inclusive('\n');
    let summary = lines.rfind(|line| !line.starts_with("warning:"))?;
    let (mut remaining_files, mut remaining_changes) = stat_totals(content(summary))?;
    let mut counted = String::from("[diffstat: +*N/-*N = N bar symbols, not line counts]\n");
    let mut unpadded = String::with_capacity(raw.len());
    let mut offset = 0;
    let mut width = None;
    let mut aligned = true;
    let mut full_width = false;
    for line in lines {
        offset += line.len();
        if line.starts_with("warning:") {
            counted.push_str(line);
            unpadded.push_str(line);
            continue;
        }
        let (path, total, bars) = stat_row(line)?;
        remaining_files = remaining_files.checked_sub(1)?;
        let chars = path.chars().count();
        aligned &= *width.get_or_insert(chars) == chars;
        full_width |= !path.ends_with(' ');
        if bars.is_empty() {
            counted.push_str(line);
            unpadded.push_str(line);
            continue;
        }
        let changes = total.parse().ok()?;
        if changes == 0 {
            return None;
        }
        remaining_changes = remaining_changes.checked_sub(changes)?;
        let row = smaller(line, counted_bars(line, bars));
        counted.push_str(row.as_deref().unwrap_or(line));
        if path.contains("=>") {
            unpadded.push_str(line);
        } else {
            let name = path.trim_end_matches(' ');
            unpadded.push_str(&line[..1 + name.len()]);
            unpadded.push_str(&line[1 + path.len()..]);
        }
    }
    if remaining_files != 0 || remaining_changes != 0 {
        return None;
    }
    if let Some(chars) = width.filter(|_| aligned && full_width) {
        let candidate = format!("[pad paths to {chars} chars]\n{unpadded}");
        if let Some(result) = smaller(&counted, candidate) {
            counted = result;
        }
    }
    counted.push_str(&raw[offset..]);
    let compressed = smaller(raw, counted);
    let display = compressed.as_deref().unwrap_or(raw);
    group_after_first(display, stat_path).or(compressed)
}

pub(super) fn diff(raw: &str, ordinary: impl Fn(&str) -> bool) -> Option<String> {
    if !human(raw)
        || raw.lines().any(|line| {
            line.starts_with("diff --cc ")
                || line.starts_with("diff --combined ")
                || line.starts_with("@@@")
                || line.starts_with("Binary files ")
                || line == "GIT binary patch"
        })
    {
        return None;
    }
    if raw
        .lines()
        .find(|line| !patch_warning(line))
        .is_some_and(|line| line.starts_with("diff --git "))
    {
        patch(raw, ordinary)
    } else if raw.lines().any(|line| {
        line.starts_with("diff ")
            || line.starts_with("@@")
            || line.starts_with("commit ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
    }) {
        None
    } else {
        diffstat(raw)
    }
}

fn commit(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("commit ") else {
        return false;
    };
    let hash = rest.split_once(' ').map_or(rest, |(hash, _)| hash);
    matches!(hash.len(), 40 | 64) && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn log(raw: &str) -> Option<String> {
    if !human(raw) || !raw.lines().next().is_some_and(commit) {
        return None;
    }
    let mut body = String::with_capacity(raw.len());
    let mut previous_author = None;
    let mut current_author = None;
    let mut in_header = false;
    let mut omitted = 0;
    for line in raw.split_inclusive('\n') {
        let text = content(line);
        if text.starts_with("commit ") {
            if !commit(text) || previous_author.is_some() && current_author.is_none() {
                return None;
            }
            previous_author = current_author.take();
            in_header = true;
        } else if text.is_empty() {
            in_header = false;
        } else if in_header && text.starts_with("Author: ") {
            if current_author.is_some() || text == "Author: " || !line.ends_with('\n') {
                return None;
            }
            current_author = Some(text);
            if previous_author == Some(text) {
                omitted += 1;
                continue;
            }
        }
        body.push_str(line);
    }
    if omitted == 0 || current_author.is_none() {
        return None;
    }
    smaller(
        raw,
        format!(
            "[compact log: {omitted} missing Author lines repeat the previous commit's author]\n{body}"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::{diff, log, status};

    fn reduced(raw: &str, output: Option<String>) -> String {
        let output = output.expect("expected profitable reduction");
        assert!(output.len() < raw.len());
        assert!(output.chars().count() < raw.chars().count());
        output
    }

    fn short(prefix: &str, count: usize) -> String {
        (0..count)
            .map(|number| format!(" M {prefix}file {number}.rs\n"))
            .collect()
    }

    fn repeated_patch(context: &str, count: usize) -> String {
        format!(
            "diff --git a/foo b/foo\n--- a/foo\n+++ b/foo\n@@ -1,{} +1,{} @@ fn example()\n{}-old value\n+new value\n",
            count + 1,
            count + 1,
            context.repeat(count)
        )
    }

    fn history(authors: &[&str]) -> String {
        authors
            .iter()
            .enumerate()
            .map(|(number, author)| {
                format!(
                    "commit {number:040x}\nAuthor: {author}\nDate:   Thursday {number}\n\n    revision {number}\n\n"
                )
            })
            .collect()
    }

    #[test]
    fn short_status_keeps_xy_branch_stash_and_suffixes() {
        let prefix = "src/very long shared directory/模块/";
        let mut raw = String::from("## main...origin/main [ahead 2, behind 3]\n");
        let states = [" M", "M ", "MM", "UU", "AA", "DD", "??", "!!", " T", " m"];
        for (number, state) in states.iter().enumerate() {
            raw.push_str(&format!("{state} {prefix}file {number}.rs\n"));
        }
        raw.push_str("## stash 2\n");
        let output = reduced(&raw, status(&raw));
        assert!(output.starts_with("## main...origin/main [ahead 2, behind 3]\n"));
        assert!(output.contains(&format!("prepend \"{prefix}\"")));
        for (number, state) in states.iter().enumerate() {
            assert!(output.contains(&format!("{state} file {number}.rs\n")));
        }
        assert!(output.ends_with("## stash 2\n"));
    }

    #[test]
    fn status_grouping_preserves_order_and_ambiguous_records() {
        let first = short("./relative/long shared prefix/", 8);
        let boundary = concat!(
            "R  old/name -> new/name\n",
            " C copied/old -> copied/new\n",
            "?? \"quoted/path\\tname\"\n",
            "warning: repeated\nwarning: repeated\n"
        );
        let second = short("/absolute/long shared prefix/", 8);
        let raw = format!("{first}{boundary}{second}");
        let output = reduced(&raw, status(&raw));
        assert!(output.contains(boundary));
        assert!(output.find("./relative/").unwrap() < output.find(boundary).unwrap());
        assert!(output.find(boundary).unwrap() < output.find("/absolute/").unwrap());
    }

    #[test]
    fn status_common_directory_handles_subdirectories_and_unicode_boundaries() {
        let raw = concat!(
            " M long/common/directory/模块/a.rs\n",
            "M  long/common/directory/模式/b.rs\n",
            "?? long/common/directory/模型/c.rs\n",
            "UU long/common/directory/模块/d.rs\n",
            "DD long/common/directory/模式/e.rs\n",
            "AA long/common/directory/模型/f.rs\n"
        );
        let output = reduced(raw, status(raw));
        assert!(output.contains("prepend \"long/common/directory/\""));
        assert!(output.contains(" M 模块/a.rs\nM  模式/b.rs\n"));
    }

    #[test]
    fn status_restarts_at_a_deeper_profitable_directory() {
        let prefix = "src/features/long nested directory/";
        let shallow = "M  src/mod.rs\n?? src/other.rs\n";
        let nested = short(prefix, 103);
        let raw = format!("{shallow}{nested}");
        let output = reduced(&raw, status(&raw));
        assert_eq!(
            output,
            format!(
                "{shallow}[paths: prepend \"{prefix}\" to next 103 suffixes]\n{}",
                short("", 103)
            )
        );
    }

    #[test]
    fn status_keeps_dots_spaces_and_final_newline_state() {
        let raw = short("../long directory/.hidden/", 8);
        let raw = raw.trim_end_matches('\n');
        let output = reduced(raw, status(raw));
        assert!(!output.ends_with('\n'));
        assert!(output.contains("../long directory/.hidden/"));
        assert!(output.ends_with(" M file 7.rs"));
    }

    #[test]
    fn status_falls_back_when_header_is_not_profitable() {
        assert!(status(" M a/one\n?? a/two\n").is_none());
        assert!(status("?? \"long/path/a\"\n?? \"long/path/b\"\n").is_none());
        assert!(status("R  old -> new\nR  old2 -> new2\n").is_none());
    }

    #[test]
    fn status_preserves_existing_long_labels_and_untracked_names() {
        let raw = format!(
            "On branch main\nChanges not staged for commit:\n{}\nUntracked files:\n\tmodified: actual-name\n",
            (0..30)
                .map(|number| format!("\tmodified:   src/模块 {number}.rs\n"))
                .collect::<String>()
        );
        let output = reduced(&raw, status(&raw));
        assert!(output.contains("M src/模块 0.rs\n"));
        assert!(output.contains("M src/模块 29.rs\n"));
        assert!(output.ends_with("Untracked files:\n\tmodified: actual-name\n"));
    }

    #[test]
    fn controls_machine_and_unsupported_forms_are_unchanged() {
        for raw in [
            " M long/path/a\0 M long/path/b\0",
            "\u{1b}[31m M long/path/a\n",
            " M long/path/a\r\n",
            "{\"status\":\" M long/path/a\"}",
        ] {
            assert!(status(raw).is_none());
            assert!(diff(raw, |_| true).is_none());
            assert!(log(raw).is_none());
        }
    }

    #[test]
    fn patch_preserves_existing_hunk_and_change_guarantees() {
        let raw = repeated_patch(" unchanged context\n", 40);
        let output = reduced(&raw, diff(&raw, |_| true));
        for needle in [
            "not a patch",
            "--- a/foo\n+++ b/foo",
            "@@ -1,41 +1,41 @@ fn example()",
            "-old value\n+new value",
            "[38 identical context lines omitted here]",
        ] {
            assert!(output.contains(needle), "{needle}");
        }
        assert_eq!(output.matches(" unchanged context\n").count(), 2);
    }

    #[test]
    fn patch_keeps_distinct_requested_context_and_proof() {
        let mut raw = String::new();
        for number in 0..4 {
            raw.push_str(&format!(
                "diff --git a/long/file{number} b/long/file{number}\nindex 1111111..2222222 100644\n--- a/long/file{number}\n+++ b/long/file{number}\n@@ -1,4 +1,4 @@ anchor\n first {number}\n second {number}\n third {number}\n-before\n+after\n"
            ));
        }
        let output = reduced(&raw, diff(&raw, |_| true));
        for number in 0..4 {
            assert!(output.contains(&format!(
                " first {number}\n second {number}\n third {number}\n"
            )));
        }
        assert_eq!(output.matches("index 1111111..2222222 100644").count(), 4);
        assert!(!output.contains("omitted"));
    }

    #[test]
    fn patch_never_folds_diagnostics_or_rejected_ordinary_lines() {
        for context in [
            " warning: repeated\n",
            " 错误: repeated\n",
            " SKIP database checks\n",
            " EXECUTED database checks\n",
            " timeout command exit 1\n",
        ] {
            let raw = repeated_patch(context, 40);
            let output = diff(&raw, |_| true).unwrap_or_else(|| raw.clone());
            assert_eq!(output.matches(context).count(), 40);
        }
        let raw = repeated_patch(" ordinary but protected\n", 40);
        let output = diff(&raw, |_| false).unwrap_or_else(|| raw.clone());
        assert_eq!(output.matches(" ordinary but protected\n").count(), 40);
    }

    #[test]
    fn patch_declines_ambiguous_binary_combined_or_truncated_input() {
        let raw = repeated_patch(" unchanged context\n", 40);
        for input in [
            raw.replace("b/foo", "b/renamed"),
            raw.replace("@@ -1,41 +1,41", "@@@ -1,41 +1,41"),
            raw.replace("@@ -1,41 +1,41", "@@ -1,42 +1,41"),
            raw.replace("--- a/foo", "GIT binary patch\n--- a/foo"),
            raw.replace(
                "--- a/foo",
                "Binary files a/foo and b/foo differ\n--- a/foo",
            ),
            raw.replace("a/foo", "a/\"foo\""),
            raw.replace("+new value\n", ""),
            String::from("diff --cc foo\n@@@ -1,2 -1,2 +1,2 @@@\n"),
            String::from("file:3: trailing whitespace.\n+bad   \n"),
            String::from(" rename old => new (100%)\n"),
        ] {
            assert!(diff(&input, |_| true).is_none(), "{input}");
        }
    }

    #[test]
    fn patch_preserves_modes_hashes_and_no_newline_markers() {
        let raw = repeated_patch(" unchanged context\n", 40)
            .replace(
                "--- a/foo",
                "old mode 100644\nnew mode 100755\nindex 123456789abcdef..123456789abcdee\n--- a/foo",
            )
            .replace(
                "-old value\n+new value\n",
                "-old value\n\\ No newline at end of file\n+new value\n\\ No newline at end of file\n",
            );
        let output = reduced(&raw, diff(&raw, |_| true));
        assert!(output.contains("old mode 100644\nnew mode 100755\n"));
        assert!(output.contains("index 123456789abcdef..123456789abcdee\n"));
        assert_eq!(output.matches("\\ No newline at end of file\n").count(), 2);
    }

    #[test]
    fn diffstat_retains_totals_paths_and_bar_scale() {
        let bars = format!("{}{}", "+".repeat(48), "-".repeat(12));
        let raw = format!(
            " src/模块 with spaces.rs    | 600 {bars}\n src/old => new.rs          | 120 {bars}\n image.bin                 | Bin 10 -> 20 bytes\n 3 files changed, 600 insertions(+), 120 deletions(-)\nwarning: repeated\nwarning: repeated\n"
        );
        let output = reduced(&raw, diff(&raw, |_| true));
        assert!(output.contains("src/模块 with spaces.rs    | 600 +*48 -*12"));
        assert!(output.contains("src/old => new.rs          | 120 +*48 -*12"));
        assert!(output.contains("not line counts"));
        assert!(output.contains(" image.bin                 | Bin 10 -> 20 bytes\n"));
        assert!(output.contains(" 3 files changed, 600 insertions(+), 120 deletions(-)\n"));
        assert!(output.ends_with("warning: repeated\nwarning: repeated\n"));
    }

    #[test]
    fn diffstat_short_bars_keep_warnings_and_exact_path_fields() {
        let paths = [
            "src/engine/longest  filename/index.rs",
            "libs/short.rs",
            "src/component/configuration.rs",
            "src/io/mod.rs",
            "src/component/ui/command_stub.rs",
            "tests/fixtures/diffstat/input.txt",
            "tests/fixtures/diffstat/output.txt",
        ];
        let warning = format!("warning: synthetic message | 80 {}\n", "+".repeat(76));
        let summary = " 7 files changed, 24 insertions(+), 12 deletions(-)\n";
        let mut raw = warning.repeat(2);
        let mut expected = format!("[pad paths to 37 chars]\n{raw}");
        for (index, path) in paths.iter().enumerate() {
            let stats = if index == 0 { "6 ++++++" } else { "5 +++--" };
            raw.push_str(&format!(" {path:37} | {stats}\n"));
            expected.push_str(&format!(" {path} | {stats}\n"));
        }
        for text in [&mut raw, &mut expected] {
            text.push_str(summary);
            text.push_str(warning.trim_end());
        }
        assert_eq!(reduced(&raw, diff(&raw, |_| true)), expected);
    }

    #[test]
    fn diffstat_declines_ambiguous_tables_and_indented_diagnostics() {
        let bars = "+".repeat(100);
        let padding = " ".repeat(50);
        let row = format!(" file.rs | 100 {bars}\n");
        let summary = " 1 file changed, 100 insertions(+)\n";
        for raw in [
            format!(" warning: unexpected | 100 {bars}\n{summary}"),
            format!(" other | text | 100 {bars}\n{summary}"),
            format!("{row}{row}{summary}"),
            format!("{row}{summary}{row}"),
            format!("{row} 1 file changed, 99 insertions(+)\n"),
            format!(" file.rs{padding} | 2 ++\n 1 file changed, 2 insertions(+)\n"),
            format!("{row} 1 file changed in another process\n"),
            format!("{row} 1 file changed, 100 insertions(+)\n1\t0\tfile.rs\n"),
        ] {
            assert!(diff(&raw, |_| true).is_none(), "{raw}");
        }
    }

    #[test]
    fn diffstat_rejects_unprofitable_or_machine_like_input() {
        for raw in [
            " one | 2 +-\n 1 file changed, 1 insertion(+), 1 deletion(-)\n",
            "12\t3\tfile\n",
            "file | 12 ++++++++++++++++++++++++++++++++++++++++\n",
        ] {
            assert!(diff(raw, |_| true).is_none());
        }
    }

    #[test]
    fn log_preserves_hashes_dates_messages_author_transitions() {
        let first = "Mock Person <user@example.invalid>";
        let second = "Other Person <other@example.invalid>";
        let raw = history(&[first, first, first, second, second, first, first, first]);
        let output = reduced(&raw, log(&raw));
        assert_eq!(output.matches("Author: Mock Person").count(), 2);
        assert_eq!(output.matches("Author: Other Person").count(), 1);
        assert!(output.contains("5 missing Author lines"));
        for number in 0..8 {
            assert!(output.contains(&format!("commit {number:040x}\n")));
            assert!(output.contains(&format!("Date:   Thursday {number}\n")));
            assert!(output.contains(&format!("    revision {number}\n")));
        }
    }

    #[test]
    fn log_does_not_rewrite_messages_graphs_merge_or_patch_evidence() {
        let raw = history(&["Mock Person <user@example.invalid>"; 12]).replace(
            "    revision 5",
            "    Author: not metadata\n    revision 5\nwarning: repeated\nwarning: repeated",
        );
        let output = reduced(&raw, log(&raw));
        assert!(output.contains("    Author: not metadata\n"));
        assert_eq!(output.matches("warning: repeated\n").count(), 2);
        let graph = raw.replace("commit ", "* commit ");
        assert!(log(&graph).is_none());
        let show = format!("{raw}{}", repeated_patch(" Author: source code\n", 40));
        let output = reduced(&show, log(&show));
        assert!(output.ends_with(&repeated_patch(" Author: source code\n", 40)));
        let merge = raw.replace("Author: Mock", "Merge: 1234567 7654321\nAuthor: Mock");
        let output = reduced(&merge, log(&merge));
        assert_eq!(output.matches("Merge: 1234567 7654321\n").count(), 12);
    }

    #[test]
    fn log_handles_full_sha256_missing_metadata_and_small_inputs() {
        let raw = history(&["Mock Person <user@example.invalid>"; 12]);
        let wide = raw.replace(&"0".repeat(39), &"0".repeat(63));
        let output = reduced(&wide, log(&wide));
        assert!(output.contains(&format!("commit {}\n", "0".repeat(64))));
        assert!(log("commit abcdef\nAuthor: Somebody\n").is_none());
        assert!(log(&history(&["A", "A"])).is_none());
        let missing = raw.replacen("Author: Mock Person <user@example.invalid>\n", "", 2);
        let output = reduced(&missing, log(&missing));
        assert!(output.contains("Author: Mock Person <user@example.invalid>\n"));
    }

    #[test]
    fn grouped_status_round_trips_exact_paths_and_columns() {
        let mut raw = String::from("## topic...origin/topic [ahead 4]\n");
        for prefix in [
            "src/long common directory/",
            "../other/long directory/",
            "/root/long absolute path/",
            "路径/很长的相同目录/",
        ] {
            for number in 0..50 {
                let columns = [" M", "M ", "??", "UU", "AA", "DD"][number % 6];
                raw.push_str(&format!("{columns} {prefix}  file.{number} .rs \n"));
            }
            raw.push_str("R  old -> new\n");
        }
        let output = reduced(&raw, status(&raw));
        let mut prefix = "";
        let mut remaining = 0;
        let mut restored = String::new();
        for line in output.split_inclusive('\n') {
            if let Some(header) = line.strip_prefix("[paths: prepend \"") {
                assert_eq!(remaining, 0);
                let (directory, rest) = header.split_once("\" to next ").unwrap();
                prefix = directory;
                remaining = rest
                    .strip_suffix(" suffixes]\n")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
            } else if remaining != 0 {
                restored.push_str(&line[..3]);
                restored.push_str(prefix);
                restored.push_str(&line[3..]);
                remaining -= 1;
            } else {
                restored.push_str(line);
            }
        }
        assert_eq!(remaining, 0);
        assert_eq!(restored, raw);
    }

    #[test]
    fn patch_repetition_round_trips_multiple_runs_and_hunks() {
        let raw = format!(
            "diff --git a/foo b/foo\n--- a/foo\n+++ b/foo\n@@ -1,31 +1,31 @@ first\n{}-old\n+new\n{}@@ -40,26 +40,26 @@ second\n{}-before\n+after\n",
            " leading context\n".repeat(12),
            " trailing context\n".repeat(18),
            " next context\n".repeat(25)
        );
        let output = reduced(&raw, diff(&raw, |_| true));
        let mut restored = String::from("diff --git a/foo b/foo\n");
        let mut previous = "";
        for line in output.split_inclusive('\n').skip(1) {
            if let Some(count) = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(" identical context lines omitted here]\n"))
            {
                for _repetition in 0..count.parse::<usize>().unwrap() {
                    restored.push_str(previous);
                }
            } else {
                restored.push_str(line);
                previous = line;
            }
        }
        assert_eq!(restored, raw);
    }

    #[test]
    fn patch_short_repetition_and_small_output_do_not_expand() {
        let raw = repeated_patch(" \n", 3);
        assert!(diff(&raw, |_| true).is_none());
        let raw = format!(
            "diff --git a/long/filename b/long/filename\n--- a/long/filename\n+++ b/long/filename\n@@ -1,2001 +1,2001 @@\n{}-old\n+new\n",
            (0..500)
                .map(|number| format!(" \n \n \n distinct {number}\n"))
                .collect::<String>()
        );
        let output = reduced(&raw, diff(&raw, |_| true));
        assert!(!output.contains("omitted"));
        assert_eq!(output.matches(" \n").count(), 1500);
    }

    #[test]
    fn status_never_factors_copy_rename_or_quoted_path_columns() {
        let raw = concat!(
            "R  very/long/common/old1 -> very/long/common/new1\n",
            " R very/long/common/old2 -> very/long/common/new2\n",
            "C  very/long/common/old3 -> very/long/common/new3\n",
            " C very/long/common/old4 -> very/long/common/new4\n",
            "?? \"very/long/common/quoted path one\"\n",
            "?? \"very/long/common/quoted path two\"\n",
            " M C:/very/long/common/absolute-one\n",
            " M C:/very/long/common/absolute-two\n"
        );
        assert!(status(raw).is_none());
    }

    #[test]
    fn oversized_blocks_decline_before_allocating_a_candidate() {
        let raw = " M long/path/file\n".repeat(70_000);
        assert!(status(&raw).is_none());
        assert!(diff(&raw, |_| true).is_none());
        assert!(log(&raw).is_none());
    }

    #[test]
    fn representative_measurements() {
        let status_raw = short("src/features/compact/shared/module/", 120);
        let patch_raw = repeated_patch(" unchanged context with meaningful spacing\n", 40);
        let stat_raw = format!(
            "{} 20 files changed, 10000 insertions(+), 2000 deletions(-)\n",
            (0..20)
                .map(|number| format!(
                    " path/to/file{number:02}.rs | 600 {}{}\n",
                    "+".repeat(50),
                    "-".repeat(10)
                ))
                .collect::<String>()
        );
        let log_raw = history(&["Mock Person <user@example.invalid>"; 25]);
        for (name, raw, output) in [
            ("status", &status_raw, status(&status_raw)),
            ("patch", &patch_raw, diff(&patch_raw, |_| true)),
            ("diffstat", &stat_raw, diff(&stat_raw, |_| true)),
            ("log", &log_raw, log(&log_raw)),
        ] {
            let output = reduced(raw, output);
            println!(
                "{name}: bytes {} -> {}; chars {} -> {}",
                raw.len(),
                output.len(),
                raw.chars().count(),
                output.chars().count()
            );
        }
    }

    #[test]
    fn patch_trailing_duplicate_warnings_keep_both_complete_files() {
        let file = concat!(
            "diff --git a/src/core/module.rs b/src/core/module.rs\n",
            "index 1234567..7654321 100644\n",
            "--- a/src/core/module.rs\n+++ b/src/core/module.rs\n",
            "@@ -1,2 +1,2 @@ fn check()\n SKIP proof\n-old!\n+new!\n"
        );
        let raw = format!("{file}{file}warning: testing\nwarning: testing\n");
        assert_eq!(raw.chars().count(), 402);
        let output = reduced(&raw, diff(&raw, |_| true));
        let body = output
            .strip_prefix("[compact diff: not a patch, a=b file headers]\n")
            .unwrap();
        assert_eq!(body.matches("[a=b] src/core/module.rs\n").count(), 2);
        let restored = body
            .replace(
                "[a=b] src/core/module.rs\n",
                "diff --git a/src/core/module.rs b/src/core/module.rs\n",
            )
            .replace(
                "@@ -",
                "--- a/src/core/module.rs\n+++ b/src/core/module.rs\n@@ -",
            );
        assert_eq!(restored, raw);
        println!("warning patch chars 402 -> {}", output.chars().count());
        let no_newline = format!("warning: testing\n{file}{}", file.trim_end_matches('\n'));
        let output = reduced(&no_newline, diff(&no_newline, |_| true));
        assert!(output.ends_with("\n-old!\n+new!"));
    }

    #[test]
    fn patch_boundary_warnings_preserve_all_hunks_and_line_endings() {
        use super::{Family, Profile, display};

        let mut raw = String::from("warning: before  \n");
        let mut expected = String::from("[compact diff: not a patch, a=b file headers]\n");
        expected.push_str(&raw);
        for (path, count) in [("src/模块/first.rs", 7), ("src/engine/next.rs", 6)] {
            raw.push_str(&format!("diff --git a/{path} b/{path}\n"));
            expected.push_str(&format!("[a=b] {path}\n"));
            let metadata = "old mode 100644\nnew mode 100755\nindex 111abcd..222abcd\n";
            raw.push_str(metadata);
            expected.push_str(metadata);
            raw.push_str(&format!("--- a/{path}\n+++ b/{path}\n"));
            for index in 1..=count {
                let start = index * 10;
                let hunk = format!(
                    "@@ -{start},3 +{start},3 @@ fn check_{index}()\n warning: context\n SKIP: {index}\n-warning: removed\n+warning: added  \n"
                );
                raw.push_str(&hunk);
                expected.push_str(&hunk);
            }
            let trailer = "\\ No newline at end of file\nwarning: testing\nwarning: testing\n";
            raw.push_str(trailer);
            expected.push_str(trailer);
        }
        for ending in ["\n", "\r\n"] {
            for suffix in ["", "warning: trailing 界  "] {
                let input = format!("{raw}{suffix}").replace('\n', ending);
                let shown = format!("{expected}{suffix}").replace('\n', ending);
                for profile in [Profile::Safe, Profile::Full] {
                    assert!(display(Family::GitDiff, &input, profile).is_none());
                }
                for profile in [Profile::Balanced, Profile::Aggressive] {
                    let output = reduced(&input, display(Family::GitDiff, &input, profile));
                    assert_eq!(output, shown);
                }
            }
        }
    }

    #[test]
    fn patch_warnings_keep_the_literal_header_variant_and_size_guards() {
        let file = repeated_patch(" unchanged context\n", 40);
        let warning = "warning: testing\n";
        let input = format!("{warning}{file}{warning}");
        let output = reduced(&input, diff(&input, |_| true));
        assert_eq!(
            output,
            format!(
                "[compact diff: not a patch]\n{warning}--- a/foo\n+++ b/foo\n@@ -1,41 +1,41 @@ fn example()\n unchanged context\n[38 identical context lines omitted here]\n unchanged context\n-old value\n+new value\n{warning}"
            )
        );
        let tiny = repeated_patch("", 0).replace("foo", "中文名");
        assert!(diff(&format!("{warning}{tiny}{warning}"), |_| true).is_none());
        assert!(diff(&warning.repeat(20), |_| true).is_none());
    }

    #[test]
    fn patch_warnings_cannot_split_or_complete_invalid_records() {
        let file = repeated_patch(" unchanged context\n", 40);
        let warning = "warning: testing\n";
        for invalid in [
            "warning:",
            "warning:  \t",
            "warning:no space",
            " warning: indented",
            "Warning: wrong case",
            "warning: control\0",
            "warning: broken\rline",
            "warning: first\ncontinuation",
            "warning: done\n+extra change",
            "warning: done\n@@ -50 +50 @@\n-before\n+after",
            "warning: done\nGIT binary patch",
            "warning: done\nBinary files a/foo and b/foo differ",
            "warning: done\nrename from foo\nrename to other",
            "warning: done\ndiff --git a/foo b/foo",
        ] {
            let raw = format!("{file}{invalid}\n{file}");
            assert!(diff(&raw, |_| true).is_none(), "{invalid:?}");
        }
        for invalid in [
            file.replace("--- a/foo", "warning: inside header\n--- a/foo"),
            file.replace("@@ -", "warning: before first hunk\n@@ -"),
            file.split_once("@@ -").unwrap().0.to_owned(),
            file.replace("-old value", "warning: inside hunk\n-old value"),
            file.replace("+new value\n", warning),
            file.replace("+new value\n", ""),
            file.replace("-1,41", "-1,42"),
            file.replace("b/foo", "b/renamed"),
            file.replace("--- a/foo", "index invalid\n--- a/foo"),
            file.replace("@@ -", "@@@ -"),
            file.replace("@@ -", "rename from foo\nrename to bar\n@@ -"),
        ] {
            let raw = format!("{warning}{file}{warning}{invalid}{warning}");
            assert!(diff(&raw, |_| true).is_none(), "{invalid:?}");
        }
    }

    fn mixed_patch() -> String {
        let added = "src/implementation/component/group-1.rs";
        let modified = "src/implementation/component/group-2.rs";
        let deleted = "src/implementation/component/group-3.rs";
        let warnings = "warning: synthetic message  \nwarning: synthetic message  \n";
        format!(
            "{warnings}diff --git a/{added} b/{added}\nnew file mode 100644\nindex 0000000..abcdef1\n--- /dev/null\n+++ b/{added}\n@@ -0,0 +1,2 @@\n+++ added header  \n+EXECUTED 模块\n\\ No newline at end of file\n\
             {warnings}diff --git a/{modified} b/{modified}\nindex 123abc4..456def7 100644\n--- a/{modified}\n+++ b/{modified}\n@@ -1,2 +1,2 @@ first\n SKIP evidence\n-old\n+new\n@@ -15 +15 @@ second\n-before\n+after\n\
             {warnings}diff --git a/{deleted} b/{deleted}\ndeleted file mode 100755\nindex abcdef1..0000000\n--- a/{deleted}\n+++ /dev/null\n@@ -1,2 +0,0 @@\n--- a/removed\n-warning: repeated\n\\ No newline at end of file\n{warnings}"
        )
    }

    fn expand_mixed(display: &str, ending: &str) -> String {
        let mut rows = display.split_inclusive('\n');
        assert_eq!(
            rows.next().unwrap(),
            format!("[compact diff: not a patch, a=b; new/deleted use /dev/null]{ending}")
        );
        let mut headers = None;
        let mut expanded = String::new();
        for row in rows {
            if let Some(path) = row.strip_prefix("[a=b] ") {
                let path = path.strip_suffix(ending).unwrap();
                expanded.push_str(&format!("diff --git a/{path} b/{path}{ending}"));
                headers = Some((format!("a/{path}"), format!("b/{path}")));
                continue;
            }
            if let Some((old, new)) = &mut headers {
                if row.starts_with("new file mode ") {
                    *old = "/dev/null".to_owned();
                } else if row.starts_with("deleted file mode ") {
                    *new = "/dev/null".to_owned();
                } else if row.starts_with("@@ ") {
                    expanded.push_str(&format!("--- {old}{ending}+++ {new}{ending}"));
                    headers = None;
                }
            }
            expanded.push_str(row);
        }
        assert!(headers.is_none());
        expanded
    }

    #[test]
    fn mixed_regular_files_restore_headers_evidence_warnings_and_endings() {
        use super::{Family, Profile, display};

        let raw = mixed_patch();
        for ending in ["\n", "\r\n"] {
            for original in [&raw[..], raw.trim_end_matches('\n')] {
                let input = original.replace('\n', ending);
                for profile in [Profile::Safe, Profile::Full] {
                    assert!(display(Family::GitDiff, &input, profile).is_none());
                }
                for profile in [Profile::Balanced, Profile::Aggressive] {
                    let output = reduced(&input, display(Family::GitDiff, &input, profile));
                    assert_eq!(output.matches("[a=b] ").count(), 3);
                    assert_eq!(expand_mixed(&output, ending), input);
                    println!(
                        "mixed bytes {} -> {}, chars {} -> {}",
                        input.len(),
                        output.len(),
                        input.chars().count(),
                        output.chars().count()
                    );
                }
            }
        }
    }

    #[test]
    fn single_regular_files_accept_optional_index_and_require_full_legend_savings() {
        let path = "src/implementation/模块/group.rs";
        let added = format!(
            "diff --git a/{path} b/{path}\nnew file mode 100755\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+one"
        );
        let deleted = format!(
            "diff --git a/{path} b/{path}\ndeleted file mode 100644\n--- a/{path}\n+++ /dev/null\n@@ -1 +0,0 @@\n---\n\\ No newline at end of file"
        );
        for input in [
            added.clone(),
            deleted.clone(),
            added.replace("--- ", "index 0000000000..fEdCba9876\n--- "),
            deleted.replace("--- a/", "index FEED..0000\n--- a/"),
            format!("{added}\n{deleted}"),
            format!("{}{deleted}", repeated_patch(" unchanged context\n", 40)),
        ] {
            let output = reduced(&input, diff(&input, |_| true));
            assert_eq!(expand_mixed(&output, "\n"), input);
        }
        for short in ["x", "界界界界界界"] {
            assert!(diff(&added.replace(path, short), |_| true).is_none());
            assert!(diff(&deleted.replace(path, short), |_| true).is_none());
        }
    }

    #[test]
    fn mixed_files_require_unambiguous_regular_metadata_and_null_sides() {
        let raw = mixed_patch();
        for (before, after) in [
            ("new file mode 100644\n", ""),
            ("deleted file mode 100755\n", ""),
            ("new file mode", "deleted file mode"),
            ("new file mode 100644", "new file mode 120000"),
            ("deleted file mode 100755", "deleted file mode 160000"),
            ("100755\n", "100755 \n"),
            ("456def7 100644", "456def7 120000"),
            ("456def7 100644", "0000000 100644"),
            ("0000000..abcdef1", "aaaaaaa..abcdef1"),
            ("0000000..abcdef1", "0000000..0000000"),
            ("abcdef1..0000000", "abcdef1..1234567"),
            ("abcdef1..0000000", "0000000..0000000"),
            ("abcdef1..0000000", "abcdef1..0000000 100644"),
            ("abcdef1..0000000", "abcdefg..0000000"),
            ("index abcdef1", "index abcdef1..0000000\nindex abcdef1"),
            (
                "--- /dev/null",
                "--- a/src/implementation/component/group-1.rs",
            ),
            (
                "+++ /dev/null",
                "+++ b/src/implementation/component/group-3.rs",
            ),
            ("+++ /dev/null", "+++ /dev/null\t"),
            ("--- /dev/null", "--- /dev/null\nwarning: inside headers"),
            ("+++ b/src", "+++ b/elsewhere"),
            ("diff --git a/src", "diff --git a/other"),
            (
                "deleted file mode",
                "rename from foo\nrename to bar\ndeleted file mode",
            ),
            ("new file mode", "copy from foo\ncopy to bar\nnew file mode"),
            ("--- /dev/null", "GIT binary patch"),
            ("--- /dev/null", "Binary files /dev/null and b/foo differ"),
        ] {
            let invalid = raw.replacen(before, after, 1);
            assert!(diff(&invalid, |_| true).is_none(), "{after:?}");
        }
        for path in [
            "",
            "/root",
            "../escape",
            "C:/root",
            "dir/.git/file",
            "./file",
            "a//file",
            "a/",
            "a b/name",
            "\"name\"",
            "a\tb",
            "a\\b",
        ] {
            let invalid = raw.replace("src/implementation/component/group-3.rs", path);
            assert!(diff(&invalid, |_| true).is_none(), "{path:?}");
        }
    }

    #[test]
    fn mixed_files_reject_broken_counts_rows_and_newline_markers_as_a_block() {
        use super::{Family, Profile, display};

        let raw = mixed_patch();
        for (before, after) in [
            ("-0,0", "-1,0"),
            ("-0,0", "-0"),
            ("+0,0", "+4,0"),
            ("-1,2 +0,0", "-3,2 +0,0"),
            ("-0,0 +1,2", "-0,0 +3,2"),
            ("-0,0 +1,2", "-0,0 +1,1"),
            ("-1,2 +0,0", "-1,3 +0,0"),
            ("-1,2 +0,0", "-1,2 +0,9999999999999999999999"),
            ("+EXECUTED", "-EXECUTED"),
            ("-warning: repeated", "+warning: repeated"),
            ("--- a/removed", " context"),
            ("--- a/removed", "warning: in hunk"),
            (
                "--- a/removed",
                "--- a/removed\n\\ No newline at end of file",
            ),
            ("+EXECUTED", "\\ No newline at end of file\n+EXECUTED"),
            ("+EXECUTED", "@@ -0,0 +1 @@\n+EXECUTED"),
            (
                "\\ No newline at end of file",
                "\\ No newline at end of file ",
            ),
            (
                "\\ No newline at end of file",
                "\\ No newline at end of file\n\\ No newline at end of file",
            ),
            ("\\ No newline at end of file", "@@ -0,0 +1 @@\n+more"),
            ("+new\n", "+new\n\\ No newline at end of file\n"),
            ("+after", "+after\r"),
        ] {
            let invalid = raw.replacen(before, after, 1);
            assert!(
                display(Family::GitDiff, &invalid, Profile::Balanced).is_none(),
                "{after:?}"
            );
        }
        let truncated = raw.split_once("-warning: repeated").unwrap().0;
        assert!(diff(truncated, |_| true).is_none());
        assert!(diff(&format!("{raw}diff --git a/foo b/foo\n"), |_| true).is_none());
    }

    #[test]
    fn mixed_files_preserve_all_rows_at_the_block_limit() {
        let mut input = mixed_patch();
        input.push_str("warning: ");
        input.push_str(&"x".repeat(crate::compact::reducer::BLOCK_BYTES - input.len()));
        let output = reduced(&input, diff(&input, |_| true));
        assert_eq!(expand_mixed(&output, "\n"), input);
        input.push('x');
        assert!(diff(&input, |_| true).is_none());
    }
}

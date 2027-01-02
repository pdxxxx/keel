mod references;
mod suffix;

use super::{Family, Kind, Profile};
use std::collections::HashSet;

const MAX_INPUT_BYTES: usize = crate::compact::reducer::BLOCK_BYTES;
const MAX_CONTEXT_CANDIDATES: usize = 8;
const MARKER: &str = "[rg :N: -N- = same path]";

#[derive(Clone, Copy)]
pub(in crate::compact) struct Hit<'a> {
    pub path: &'a str,
    pub number: &'a str,
    pub body: &'a str,
    pub message: &'a str,
}

impl Hit<'_> {
    /// A colon followed by digits in context code is not a hit. For a new
    /// path containing "-N-" require a second hit under the same prefix.
    pub fn confirmed(&self, adjacent: [Option<&str>; 2]) -> bool {
        let ambiguous = self.path.split_inclusive('-').any(|part| {
            part.strip_suffix('-')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        !ambiguous
            || adjacent.into_iter().flatten().any(|line| {
                line.strip_prefix(self.path)
                    .and_then(|s| s.strip_prefix(':'))
                    .and_then(|s| Numbered::parse(s, false))
                    .is_some_and(|other| {
                        other.suffix.starts_with(':') && other.number != self.number
                    })
            })
    }
}

pub(in crate::compact) fn plain_hit(row: &str) -> Option<Hit<'_>> {
    let path = hit_path(row).or_else(|| bare_hit(row).then_some(""))?;
    let location = &row[path.len()..];
    let record = Numbered::parse(location, !path.is_empty())?;
    Some(Hit {
        path,
        number: record.number,
        body: &location[usize::from(!path.is_empty()) + record.number.len() + 1..],
        message: record.text,
    })
}

/// The pipeline may start inside a group, or contain only context. Preserve
/// every location, delimiter and body, including repeated or very long lines.
pub(in crate::compact) fn context_view(raw: &str) -> Option<String> {
    if let Some(grouped) = group_with_profile(raw, Profile::Safe) {
        return Some(grouped);
    }
    if !safe_text(raw) {
        return None;
    }
    // For bare records use one consistent scale, so two-space and four-space
    // indentation never collapse to the same nesting level. Leave tabs alone.
    let mut unit = 4;
    let mut context = false;
    for row in raw.lines().filter(|row| !row.is_empty() && *row != "--") {
        let record = Numbered::parse(row, false)?;
        context |= record.suffix == "-";
        let indent = record.text.len() - record.text.trim_start_matches(' ').len();
        if !indent.is_multiple_of(unit) {
            if !indent.is_multiple_of(2) {
                return None;
            }
            unit = 2;
        }
    }
    if !context {
        return None;
    }
    let mut display = String::with_capacity(raw.len());
    for row in raw.split_inclusive('\n') {
        let Some(record) = Numbered::parse(row, false) else {
            display.push_str(row);
            continue;
        };
        if !can_share_path(record.text) {
            display.push_str(row);
            continue;
        }
        let body = record.text.trim_start_matches(' ');
        let indent = record.text.len() - body.len();
        display.push_str(record.number);
        display.push_str(record.suffix);
        display.push_str(&record.text[..indent / unit]);
        display.push_str(body);
        display.push_str(record.ending);
    }
    (display.len() < raw.len()).then_some(display)
}

#[cfg(test)]
pub(super) fn group_matches(raw: &str) -> Option<String> {
    group_with_profile(raw, Profile::Balanced)
}

pub(super) fn group_with_profile(raw: &str, profile: Profile) -> Option<String> {
    if raw.len() > MAX_INPUT_BYTES
        || !raw.contains('\n')
        || !safe_text(raw)
        || raw
            .lines()
            .any(|line| continuation(line) || line.starts_with("[rg "))
    {
        return None;
    }
    let mut paths: HashSet<&str> = raw.split_inclusive('\n').filter_map(hit_path).collect();
    if profile == Profile::Safe {
        paths.extend(
            raw.lines()
                .zip(raw.lines().skip(1))
                .filter_map(|(a, b)| adjacent_context_path(a, b)),
        );
    }
    if paths.is_empty() {
        if !matches!(profile, Profile::Balanced | Profile::Aggressive) || !raw.lines().any(bare_hit)
        {
            return None;
        }
        let numbered = factor_numbered(raw, false, profile);
        if let Some(candidate) = suffix::factor(raw)
            && shorter(&candidate, numbered.as_deref().unwrap_or(raw))
        {
            return Some(candidate);
        }
        return numbered;
    }
    let mut body = String::with_capacity(raw.len());
    let mut previous_path = None;
    let mut seen_hit = false;
    let mut grouped = false;
    let mut allow_references =
        paths.len() > 1 && matches!(profile, Profile::Balanced | Profile::Aggressive);
    for line in raw.split_inclusive('\n') {
        if profile != Profile::Safe && seen_hit && matches!(line, "--\n" | "--\r\n") {
            allow_references = false;
            body.push_str(line);
            continue;
        }
        let hit = hit_path(line);
        let context = context_path(line, &paths);
        let record = match (hit, context) {
            (Some(path), Context::Absent) => Some((path, true)),
            (None, Context::Unique(path)) => Some((path, false)),
            _ => None,
        }
        .and_then(|(path, is_hit)| {
            let record = Numbered::parse(&line[path.len()..], true)?;
            Some((path, is_hit, record.text))
        });
        allow_references &= matches!(record, Some((_, true, _)));
        if let Some((path, is_hit, text)) = record
            && can_share_path(text)
        {
            if previous_path != Some(path) {
                previous_path = Some(path);
                seen_hit = false;
                body.push_str(line);
            } else if is_hit && !seen_hit {
                body.push_str(line);
            } else {
                body.push_str(&line[path.len()..]);
                grouped = true;
            }
            seen_hit |= is_hit;
        } else {
            previous_path = None;
            seen_hit = false;
            body.push_str(line);
        }
    }
    if !grouped && !allow_references {
        return None;
    }
    let ending = if raw
        .find('\n')
        .is_some_and(|index| index > 0 && raw.as_bytes()[index - 1] == b'\r')
    {
        "\r\n"
    } else {
        "\n"
    };
    let mut best = None;
    if grouped {
        let numbered = if profile == Profile::Safe {
            None
        } else {
            factor_numbered(&body, true, profile)
        };
        let display = numbered.as_deref().unwrap_or(&body);
        let current = format!("{MARKER}{ending}{display}");
        if shorter(&current, raw) {
            best = Some(current);
        }
    }
    if allow_references && let Some(referenced) = references::factor(&body, ending) {
        let candidate = if grouped {
            format!("{MARKER}{ending}{referenced}")
        } else {
            referenced
        };
        if shorter(&candidate, best.as_deref().unwrap_or(raw)) {
            best = Some(candidate);
        }
    }
    best
}

fn shorter(candidate: &str, current: &str) -> bool {
    candidate.len() < current.len() && candidate.chars().count() < current.chars().count()
}

pub(in crate::compact) fn can_share_path(text: &str) -> bool {
    let line = text.trim().to_ascii_lowercase();
    // rg -M previews carry evidence of omitted bytes or additional matches.
    // Keep the complete row even beyond the normal per-file match budget.
    if log_prefix(&line)
        || line.ends_with("[omitted end of long line]")
        || line.ends_with(" more match]")
        || line.ends_with(" more matches]")
    {
        return false;
    }
    let message = line
        .split(['"', '\'', '`', '|', '(', '{', ';'])
        .next()
        .unwrap_or_default();
    match Family::OpsLog.kind(message) {
        Kind::Ordinary => return true,
        Kind::Total => return false,
        _ => {}
    }
    if diagnostic_prefix(&line)
        || message.split_once(": ").is_some_and(|(tag, detail)| {
            !tag.contains(char::is_whitespace) && diagnostic_prefix(detail.trim_start())
        })
    {
        return false;
    }
    ![
        " exited ",
        " exit code",
        " exit status",
        " level=",
        " http/",
        ": error:",
        ": warning:",
    ]
    .iter()
    .any(|boundary| message.contains(boundary))
}

fn assigned_call(suffix: &str) -> bool {
    let suffix = suffix.trim_start();
    let value = suffix
        .strip_prefix('=')
        .and_then(|value| value.strip_suffix(';'))
        .or_else(|| suffix.strip_prefix(':')?.strip_suffix(','));
    let Some((name, arguments)) = value.and_then(|value| value.trim_start().split_once('(')) else {
        return false;
    };
    arguments.ends_with(')')
        && name.contains('.')
        && name.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '_')
        })
}

fn diagnostic_prefix(line: &str) -> bool {
    let label = line
        .split([' ', '\t', ':', '[', '=', '!', '：'])
        .next()
        .unwrap_or_default();
    let suffix = &line[label.len()..];
    if !label.is_empty()
        && !suffix.starts_with("::")
        && !suffix.starts_with("!(")
        && (label.bytes().all(|byte| byte.is_ascii_alphabetic()) || label == "exit_code")
    {
        return match Family::OpsTable.kind(label) {
            Kind::Ordinary => false,
            Kind::Signal if !label.starts_with("exit") && !label.starts_with("warn") => {
                !assigned_call(suffix)
            }
            _ => true,
        };
    }
    [
        "错误",
        "异常",
        "失败",
        "警告",
        "告警",
        "超时",
        "拒绝",
        "跳过",
        "退出",
        "执行失败",
        "进程退出",
        "命令退出",
    ]
    .iter()
    .any(|label| line.starts_with(label))
}

fn log_prefix(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &line[digits..];
    if digits == 2 && rest.starts_with(':') || digits == 4 && rest.starts_with(['-', '/']) {
        return true;
    }
    if digits == 3
        && line.starts_with(['4', '5'])
        && rest.trim_start().starts_with(char::is_alphabetic)
    {
        return true;
    }
    let (label, detail) = line.split_once(' ').unwrap_or((line, ""));
    match label {
        "get" | "put" | "post" | "patch" | "delete" | "head" | "options" => detail.starts_with('/'),
        "command" | "process" | "child" => detail.contains("exit"),
        "http" | "status:" | "info" | "debug" | "trace" => true,
        _ => [
            "[",
            "--> ",
            "not ok ",
            "✖ ",
            "e   ",
            "cargo:warning",
            "level=",
            "http/",
            "status=",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix)),
    }
}

fn bare_hit(line: &str) -> bool {
    line.split_once(':').is_some_and(|(number, _)| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[derive(Clone, Copy)]
struct Numbered<'input> {
    row: &'input str,
    number: &'input str,
    ordinal: u64,
    suffix: &'input str,
    text: &'input str,
    ending: &'input str,
}

impl<'input> Numbered<'input> {
    fn parse(row: &'input str, grouped: bool) -> Option<Self> {
        let line = row.trim_end_matches(['\r', '\n']);
        let start = usize::from(grouped);
        let digits = line.get(start..)?;
        let offset = digits.bytes().take_while(u8::is_ascii_digit).count();
        let number = &digits[..offset];
        let ordinal = number.parse::<u64>().ok()?;
        if ordinal == 0 {
            return None;
        }
        let delimiter = *digits.as_bytes().get(offset)?;
        if !matches!(delimiter, b':' | b'-') || grouped && line.as_bytes()[0] != delimiter {
            return None;
        }
        let mut text = &digits[offset + 1..];
        if delimiter == b':' && bare_hit(text) {
            let (column, body) = text.split_once(':')?;
            if column.parse::<u64>().ok()? == 0 {
                return None;
            }
            text = body;
        }
        if !grouped
            && delimiter == b'-'
            && text.split_once('-').is_some_and(|(part, _)| {
                !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return None;
        }
        Some(Self {
            row,
            number,
            ordinal,
            suffix: &line[start + offset..line.len() - text.len()],
            text,
            ending: &row[line.len()..],
        })
    }

    fn consecutive(self, next: Self) -> bool {
        !self.number.starts_with('0')
            && !next.number.starts_with('0')
            && self.suffix == next.suffix
            && self.ordinal.checked_add(1) == Some(next.ordinal)
    }
}

fn common_prefix<'input>(
    first: &'input str,
    second: &str,
    grouped: bool,
    profile: Profile,
) -> &'input str {
    let indentation_only = profile == Profile::Balanced && (grouped || first.starts_with("   "));
    let mut end = 0;
    for ((index, left), right) in first.char_indices().zip(second.chars()) {
        if left != right || indentation_only && left != ' ' {
            break;
        }
        if matches!(left, ' ' | '\t' | '.' | '/' | '(' | ':' | '=') {
            end = index + left.len_utf8();
        }
    }
    let prefix = &first[..end];
    if profile == Profile::Balanced && !indentation_only && !prefix.contains(['(', '=', '.', ':']) {
        return "";
    }
    prefix
}

fn factor_numbered(raw: &str, grouped: bool, profile: Profile) -> Option<String> {
    let balanced = numbered_runs(raw, grouped, Profile::Balanced);
    if profile == Profile::Aggressive
        && let Some(stronger) = numbered_runs(raw, grouped, profile)
        && balanced
            .as_ref()
            .is_none_or(|other| shorter(&stronger, other))
    {
        return Some(stronger);
    }
    balanced
}

fn numbered_runs(raw: &str, grouped: bool, profile: Profile) -> Option<String> {
    let mut rows = raw
        .split_inclusive('\n')
        .map(|row| {
            let record = Numbered::parse(row, grouped).filter(|record| {
                Family::OpsLog.kind(record.text) == Kind::Ordinary
                    && (grouped || !log_prefix(&record.text.trim_start().to_ascii_lowercase()))
            });
            (row, record)
        })
        .peekable();
    let mut result = String::with_capacity(raw.len());
    let mut offset = 0;
    while let Some((row, first)) = rows.next() {
        result.push_str(row);
        offset += row.len();
        let (Some(first), Some(&(_, Some(second)))) = (first, rows.peek()) else {
            continue;
        };
        let repeat = first.text == second.text;
        let prefix = if repeat {
            first.text
        } else {
            common_prefix(first.text, second.text, grouped, profile)
        };
        if prefix.len() < 3 {
            continue;
        }
        let start = offset;
        let mut last = first;
        let mut count = 0;
        let mut span = repeat && profile == Profile::Aggressive;
        while let Some(&(_, Some(next))) = rows.peek() {
            if !next.text.starts_with(prefix) || repeat && next.text != prefix {
                break;
            }
            span = span && last.ending == first.ending && last.consecutive(next);
            last = next;
            count += 1;
            offset += last.row.len();
            rows.next();
        }
        let middle = &raw[start..offset - last.row.len()];
        let before = result.len();
        if span && count > 2 {
            let end_number = last.ordinal - 1;
            let lead = &second.row[..usize::from(grouped)];
            result.push_str(&format!(
                "[rg {lead}{}..{end_number}{} repeat previous text, inclusive]{}",
                second.number, second.suffix, second.ending
            ));
        } else if count > 1 {
            let meaning = if repeat {
                "= repeats previous text".to_owned()
            } else if prefix.bytes().all(|byte| byte == b' ') {
                format!("^ = {} spaces", prefix.len())
            } else {
                format!("^ expands to {prefix:?}")
            };
            result.push_str(&format!(
                "[rg next {}: {meaning}]{}",
                count - 1,
                first.ending
            ));
            for line in middle.split_inclusive('\n') {
                let record = Numbered::parse(line, grouped).unwrap();
                let location = line.len() - record.text.len() - record.ending.len();
                result.push_str(&line[..location]);
                result.push(if repeat { '=' } else { '^' });
                result.push_str(&line[location + prefix.len()..]);
            }
        }
        if result.len() - before >= middle.len()
            || result[before..].chars().count() >= middle.chars().count()
        {
            result.truncate(before);
            result.push_str(middle);
        }
        result.push_str(last.row);
    }
    (result.len() < raw.len()).then_some(result)
}

fn safe_text(raw: &str) -> bool {
    if raw.trim_start().starts_with(['{', '[', '"']) {
        return false;
    }
    let mut characters = raw.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\r' {
            if characters.peek() != Some(&'\n') {
                return false;
            }
        } else if character.is_control() && !matches!(character, '\n' | '\t') {
            return false;
        }
    }
    true
}

// Keep a Git tree name in the grouping key. Only skip its colon when
// finding the numbered location, never an arbitrary diagnostic prefix.
fn path_offset(line: &str) -> usize {
    if matches!(
        line.as_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
    ) {
        2
    } else if let Some((tree, _)) = line.split_once(':')
        && (tree == "HEAD"
            || tree
                .strip_prefix("HEAD~")
                .is_some_and(super::super::developer::count)
            || (7..=64).contains(&tree.len()) && tree.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        tree.len() + 1
    } else {
        0
    }
}

fn hit_path(line: &str) -> Option<&str> {
    let offset = path_offset(line);
    let location = line[offset..].find(':')? + offset;
    let path = &line[..location];
    if !looks_like_path(path) {
        return None;
    }
    let suffix = &line[location + 1..];
    let number_end = suffix.bytes().take_while(u8::is_ascii_digit).count();
    (number_end > 0
        && suffix.as_bytes().get(number_end) == Some(&b':')
        && suffix[..number_end].parse::<u64>().is_ok())
    .then_some(path)
}

fn looks_like_path(path: &str) -> bool {
    let rest = &path[path_offset(path)..];
    !rest.is_empty()
        && rest.trim() == rest
        && rest.contains(['/', '\\', '.'])
        && !rest.contains([':', '{', '}', '[', ']', '"', '\n', '\r', '\t'])
        && !rest.chars().all(|character| character == '.')
        && !rest
            .split(['/', '\\', '.'])
            .next()
            .is_some_and(|lead| lead.contains(' ') && Family::OpsTable.kind(lead) != Kind::Ordinary)
}

// A selection may have dropped the only matching row. Confirm the path
// where adjacent context numbers change, ignoring e.g. "-2026-" in a name.
fn adjacent_context_path<'a>(first: &'a str, second: &str) -> Option<&'a str> {
    let shared = first
        .bytes()
        .zip(second.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let path = first
        .get(..shared)?
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .strip_suffix('-')?;
    let current = Numbered::parse(&first[path.len()..], true)?;
    let next = Numbered::parse(&second[path.len()..], true)?;
    (current.consecutive(next) && looks_like_path(path)).then_some(path)
}

enum Context<'input> {
    Absent,
    Unique(&'input str),
    Ambiguous,
}

fn context_path<'input>(line: &'input str, paths: &HashSet<&str>) -> Context<'input> {
    let bytes = line.as_bytes();
    let mut cursor = 0;
    let mut candidates = 0;
    let mut found = None;
    while cursor < bytes.len() {
        if bytes[cursor] != b'-' {
            cursor += 1;
            continue;
        }
        let delimiter = cursor;
        cursor += 1;
        let number_start = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
            cursor += 1;
        }
        if cursor == number_start || bytes.get(cursor) != Some(&b'-') {
            continue;
        }
        candidates += 1;
        if candidates > MAX_CONTEXT_CANDIDATES {
            return Context::Ambiguous;
        }
        let path = &line[..delimiter];
        if paths.contains(path) && line[number_start..cursor].parse::<u64>().is_ok() {
            if found.is_some() {
                return Context::Ambiguous;
            }
            found = Some(path);
        }
    }
    found.map_or(Context::Absent, Context::Unique)
}

fn continuation(line: &str) -> bool {
    let Some(separator @ (b':' | b'-')) = line.as_bytes().first().copied() else {
        return false;
    };
    let number_end = 1 + line[1..].bytes().take_while(u8::is_ascii_digit).count();
    number_end > 1 && line.as_bytes().get(number_end) == Some(&separator)
}

#[cfg(test)]
mod tests {
    use super::{MARKER, MAX_INPUT_BYTES, group_matches};

    fn compact(raw: &str) -> String {
        let result = group_matches(raw).expect("synthetic sample must shrink");
        assert!(result.len() < raw.len());
        assert!(result.chars().count() < raw.chars().count());
        result
    }

    fn expand(result: &str) -> String {
        let (_, body) = result.split_once('\n').unwrap();
        let mut path = "";
        let mut expanded = String::new();
        for line in body.split_inclusive('\n') {
            if super::continuation(line) {
                expanded.push_str(path);
            } else if let Some(hit) = super::hit_path(line) {
                path = hit;
            } else if let Some(delimiter) = line.find("-10-") {
                path = &line[..delimiter];
            }
            expanded.push_str(line);
        }
        expanded
    }

    const REFERENCES: &str = "[rg @N=body defines; @N repeats body]";
    const COMPONENT: &str = "    render_component(资源, &configuration, state.current());  ";

    #[test]
    fn references_share_bodies_across_files_with_exact_path_and_column_spelling() {
        let other = COMPONENT.trim_end();
        let mut raw = String::new();
        let mut expected = format!("{MARKER}\r\n{REFERENCES}\r\n");
        for index in 0..16 {
            let path = format!("src/components/handler{index}.rs");
            let ending = match index {
                15 => "",
                _ if index % 2 == 0 => "\n",
                _ => "\r\n",
            };
            raw.push_str(&format!(
                "{path}:0007:09:{COMPONENT}\r\n{path}:14:{other}{ending}"
            ));
            if index == 0 {
                expected.push_str(&format!(
                    "{path}:0007:09:@1={COMPONENT}\r\n:14:@2={other}{ending}"
                ));
            } else {
                expected.push_str(&format!("{path}:0007:09:@1\r\n:14:@2{ending}"));
            }
        }
        let display = compact(&raw);
        println!(
            "reference mixed chars {} {} bytes {} {}",
            raw.chars().count(),
            display.chars().count(),
            raw.len(),
            display.len()
        );
        assert_eq!(display, expected);
    }

    #[test]
    fn references_can_stand_alone_and_keep_protected_records_and_resets() {
        let first = "src/components/first.rs";
        let last = "src/components/last.rs";
        let single = format!("{first}:001:02:{COMPONENT}\n{last}:2:{COMPONENT}");
        assert_eq!(
            compact(&single),
            format!("{REFERENCES}\n{first}:001:02:@1={COMPONENT}\n{last}:2:@1")
        );
        let mut raw = String::new();
        let mut expected = format!("{REFERENCES}\n");
        for path in [first, last] {
            for (index, text) in [
                "warning: unavailable module",
                "error: missing evidence",
                "SKIP integration case",
                "EXECUTED synthetic checks",
                "command exited with code 2",
                "HTTP/1.1 200 OK",
                "test result: ok. 12 passed",
                "[INFO] connection ready",
            ]
            .iter()
            .enumerate()
            {
                let number = index * 2 + 1;
                let diagnostic = format!("{path}:{number}:{text}\n");
                let location = format!("{path}:{}:001:", number + 1);
                raw.push_str(&format!("{diagnostic}{location}{COMPONENT}\n"));
                expected.push_str(&format!("{diagnostic}{location}@1"));
                if path == first && index == 0 {
                    expected.push_str(&format!("={COMPONENT}"));
                }
                expected.push('\n');
            }
        }
        assert_eq!(compact(&raw), expected);
    }

    #[test]
    fn references_decline_ambiguous_or_mixed_blocks_and_literal_markers() {
        let hits = (1..=12)
            .map(|index| format!("src/file{index}.rs:1:09:{COMPONENT}\n"))
            .collect::<String>();
        for boundary in [
            "--",
            "7:bare hit",
            "unrelated text",
            "rg: warning: unreadable file",
            "src/file1.rs-8-context",
            "src/file1.rs-8-code:41:ambiguous",
            "src/other.rs:0:invalid",
            "src/other.rs:1:0:invalid",
            "src/other.rs:1:@1",
            "src/other.rs:1:3:@2=warning: original",
            "src/other.rs:1:3:[rg next 3: = repeats previous text]",
            ":3:original shorthand",
            "\x1b[31mcolored",
            "binary\0data",
        ] {
            let raw = format!("{hits}{boundary}");
            assert!(group_matches(&raw).is_none(), "{boundary:?}");
        }
    }

    #[test]
    fn references_pay_for_both_legends_and_compete_with_numbered_runs() {
        let text = "x".repeat(52);
        let short_paths = format!("a.rs:1:{text}\na.rs:2:{text}\nb.rs:3:distinct");
        assert!(group_matches(&short_paths).is_none());
        let unicode = "🦀".repeat(24);
        assert!(group_matches(&format!("a.rs:1:{unicode}\nb.rs:2:{unicode}")).is_none());
        let path = "src/components/only-run.rs";
        let rows = (1..=100)
            .map(|number| format!("{path}:{number}:repeated payload\n"))
            .collect::<String>();
        let single = compact(&rows);
        assert!(single.contains("[rg next 97: = repeats previous text]"));
        let tail = "src/components/second.rs:2:distinct\n";
        assert_eq!(compact(&format!("{rows}{tail}")), format!("{single}{tail}"));
    }

    #[test]
    fn references_must_beat_numbered_runs_in_both_bytes_and_characters() {
        let path = "src/components/first.rs";
        let text = "源".repeat(8);
        let mut raw = format!("{path}:1:start\n");
        for number in 2..=11 {
            raw.push_str(&format!("{path}:{number}:{text}\n"));
        }
        raw.push_str(&format!("src/components/second.rs:4:{text}\n"));
        let body = raw.replace(&format!("\n{path}:"), "\n:");
        let numbered = super::factor_numbered(&body, true, super::Profile::Balanced).unwrap();
        let references = super::references::factor(&body, "\n").unwrap();
        assert!(references.len() < numbered.len());
        assert_eq!(references.chars().count(), numbered.chars().count());
        assert_eq!(compact(&raw), format!("{MARKER}\n{numbered}"));

        let longer = raw.replace(&text, COMPONENT);
        let expected = references.replace(&text, COMPONENT);
        assert_eq!(compact(&longer), format!("{MARKER}\n{expected}"));
    }

    #[test]
    fn references_stop_at_the_block_limit() {
        let text = "z".repeat((MAX_INPUT_BYTES - 16) / 2);
        let raw = format!("a.rs:1:{text}\nb.rs:2:{text}\n");
        assert_eq!(raw.len(), MAX_INPUT_BYTES);
        assert_eq!(
            compact(&raw),
            format!("{REFERENCES}\na.rs:1:@1={text}\nb.rs:2:@1\n")
        );
        assert!(group_matches(&format!("{raw}x")).is_none());
    }

    #[test]
    fn keeps_original_windows_hit_locations_and_every_body() {
        let raw = (1..=99)
            .map(|number| format!("C:\\long path\\src\\文件.rs:{number}:8:instance {number}\n"))
            .collect::<String>();
        let result = compact(&raw);
        assert!(result.contains("C:\\long path\\src\\文件.rs:1:8:"));
        assert!(result.contains(":53:8:instance 53"));
        assert!(result.contains(":99:8:instance 99"));
        assert_eq!(expand(&result), raw);
    }

    #[test]
    fn groups_context_before_first_hit_without_hiding_first_hit_path() {
        let path = "src/long directory/模块-2026-12.rs";
        let raw = format!(
            "{path}-10-before: body - text\n{path}-11-second\n{path}-12-third\n{path}:13:8:hit\n{path}-14-after\n{path}:15:9:last"
        );
        let result = compact(&raw);
        assert!(result.contains(&format!("{path}-10-before: body - text\n-11-second\n-12-third\n{path}:13:8:hit\n-14-after\n:15:9:last")));
        assert_eq!(expand(&result), raw);
        assert!(!result.ends_with('\n'));
    }

    #[test]
    fn preserves_crlf_mixed_endings_and_trailing_spaces() {
        let path = "C:/very long directory/原始.rs";
        let raw = format!(
            "{path}:001:0008:  first  \r\n{path}-10-\t context \r\n{path}:003:2:你好:44: -5-\n{path}:004:9:last\r\n"
        );
        let result = compact(&raw);
        assert!(result.starts_with(&format!("{MARKER}\r\n")));
        assert_eq!(expand(&result), raw);
    }

    #[test]
    fn tree_prefix_is_part_of_the_path_in_hits_and_selected_context() {
        let head = "HEAD:src/long directory/file.rs";
        let hash = "a12b34c:src/long directory/file.rs";
        let numeric = "1234567:src/long directory/file.rs";
        let raw = format!(
            "{head}:10:03:x\n{head}-11-after\n{hash}:10:03:x\n{hash}-11-after\n{numeric}:10:05:x\n{numeric}-11-after\n"
        );
        let grouped = compact(&raw);
        assert_eq!(expand(&grouped), raw);
        for path in [head, hash, numeric] {
            assert!(grouped.contains(&format!("{path}:10:")));
            let selected = format!("{path}-20-one\n{path}-21-two\n{path}-22-three\n");
            assert_eq!(
                super::context_view(&selected).unwrap(),
                format!("{MARKER}\n{path}-20-one\n-21-two\n-22-three\n")
            );
        }
        for prefix in ["warning", "fatal", "rg", "not-a-tree", "HEAD:other"] {
            assert!(super::plain_hit(&format!("{prefix}:src/file.rs:10:07:error")).is_none());
        }
    }

    #[test]
    fn resets_runs_at_separators_diagnostics_and_path_changes() {
        let first = "src/a considerably long directory/first.rs";
        let second = "src/another long directory/second.rs";
        let diagnostics = "--\nwarning: repeated warning\nwarning: repeated warning\n警告：证据不可省略\nSKIP database\nEXECUTED unit\nexit 2 timeout 5s total 4\n";
        let raw = format!(
            "{first}:1:a\n{first}:2:b\n{diagnostics}{first}:3:c\n{first}:4:d\n{second}:1:e\n{second}:2:f\n{first}:5:g\n{first}:6:h\n"
        );
        let result = compact(&raw);
        assert!(result.contains(diagnostics));
        assert!(result.contains(&format!("{first}:3:c")));
        assert!(result.contains(&format!("{second}:1:e")));
        assert!(result.contains(&format!("{first}:5:g")));
        assert_eq!(expand(&result), raw);
    }

    #[test]
    fn leaves_dates_unrelated_records_and_bare_numbers_verbatim() {
        let path = "src/a sufficiently long directory/file.rs";
        let untouched =
            "2026-12-31 release\n12:8:bare hit\n13-context\n- leading dash\nstrange:path:entry\n";
        let raw = format!("{path}:1:a\n{path}:2:b\n{untouched}{path}:3:c\n{path}:4:d\n");
        let result = compact(&raw);
        assert!(result.contains(untouched));
        assert_eq!(expand(&result), raw);
    }

    #[test]
    fn refuses_short_unknown_machine_and_control_inputs() {
        for raw in [
            "",
            "a.rs:1:x\na.rs:2:y\n",
            "12:8:bare\n13:8:bare\n",
            "warning:1:message\nwarning:2:message\n",
            "警告:1:message\n警告:2:message\n",
            "{\"file.rs:1:field\":true}\n",
            "[\"file.rs:1:field\"]\n",
            "src/long enough file.rs:1:hit\0src/long enough file.rs:2:hit",
            "src/file.rs:1:hit\rprogress",
            "src/file.rs:1:hit\u{1b}[0m",
            "src/file.rs:1:hit\u{85}hidden",
            "src/file.rs-10-context\nsrc/file.rs-11-context\n",
        ] {
            assert!(group_matches(raw).is_none(), "{raw:?}");
        }
    }

    #[test]
    fn ambiguous_known_context_prefixes_stay_verbatim() {
        let first = "src/a very long directory/file.rs";
        let second = format!("{first}-10-part");
        let ambiguous = format!("{second}-11-context\n");
        let raw = format!(
            "{first}:1:a\n{first}:2:b\n{second}:3:c\n{second}:4:d\n{ambiguous}{first}:5:e\n{first}:6:f\n"
        );
        let result = compact(&raw);
        assert!(result.contains(&ambiguous));
        assert!(result.contains(&format!("{first}:5:e")));
    }

    #[test]
    fn context_that_also_looks_like_a_hit_stays_verbatim() {
        let path = "src/a sufficiently long directory/file.rs";
        let ambiguous = format!("{path}-10-code:20:body\n");
        let raw = format!("{path}:1:a\n{path}:2:b\n{ambiguous}{path}:3:c\n{path}:4:d\n");
        assert!(compact(&raw).contains(&ambiguous));
    }

    #[test]
    fn bounds_adversarial_candidate_scanning_and_input_size() {
        let path = "src/a sufficiently long directory/file.rs";
        let repeated = format!("{path}-10-{}context\n", "1-".repeat(3000));
        let raw = format!("{path}:1:a\n{path}:2:b\n{repeated}{path}:3:c\n{path}:4:d\n");
        assert!(compact(&raw).contains(&repeated));
        assert!(group_matches(&"x".repeat(MAX_INPUT_BYTES + 1)).is_none());
    }

    #[test]
    fn refuses_preexisting_shorthand_collisions() {
        for collision in [
            ":12:unrelated\n",
            "-12-unrelated\n",
            "-12-file.rs:3:8:hit\n",
            ":12:file.rs:3:8:hit\n",
        ] {
            let path = "src/a sufficiently long directory/file.rs";
            let raw = format!("{path}:1:a\n{path}:2:b\n{collision}{path}:3:c\n{path}:4:d\n");
            assert!(group_matches(&raw).is_none());
        }
    }

    #[test]
    fn two_short_hits_shrink_including_the_marker() {
        let path = "src/compact/formats/example.rs";
        let raw = format!("{path}:1:a\n{path}:2:b");
        assert_eq!(expand(&compact(&raw)), raw);
    }

    #[test]
    fn keeps_very_long_distinct_hit_bodies_without_truncation() {
        let path = "-leading/long directory/123-file-456.rs";
        let raw = (1..=8)
            .map(|number| {
                format!(
                    "{path}:{number}:8:{}末尾{number}\n",
                    "long body ".repeat(300)
                )
            })
            .collect::<String>();
        assert_eq!(expand(&compact(&raw)), raw);
    }

    #[test]
    fn preserves_number_spelling_and_byte_offsets() {
        let path = "./long relative directory/文件.rs";
        let raw =
            format!("{path}:0001:00008:first\n{path}:0002:00016:second\n{path}:0003:00256:last\n");
        let result = compact(&raw);
        assert!(result.contains(":0002:00016:second"));
        assert!(result.contains(":0003:00256:last"));
        assert_eq!(expand(&result), raw);
    }
}

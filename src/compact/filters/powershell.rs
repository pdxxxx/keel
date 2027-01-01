//! Final text already rendered by PowerShell. Operations have no recoverable
//! transcript, so never sample rows, shorten identifiers or fold repetitions.
use super::Output;
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn diagnostic(row: &str) -> bool {
    static DIAGNOSTIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^[ \t]*(?:(?i-u:(?:[a-z]+-[a-z]+|gc|gci|dir|ls|cat|head|tail|rg|",
            r"errors?|warnings?|fatal|exception|categoryinfo|fullyqualifiederrorid)[ \t]*:",
            r"|\+ +(?:CategoryInfo|FullyQualifiedErrorId)|At line:)|所在位置|错误[:：]|警告[:：])"
        ))
        .unwrap()
    });
    DIAGNOSTIC.is_match(row)
}

pub(super) fn table(text: &str) -> Output {
    let mut out = Output::default();
    let body = text.trim_matches('\n');
    if !body.contains('\t')
        && let Some(display) = columns(body).or_else(|| properties(body))
    {
        out.push(display);
    }
    out
}

// PowerShell underlines labels, not the full field width. Either side can
// be right-aligned. Require a shared blank separator in every inter-label
// gap rather than splitting values (or collapsing empty cells) on whitespace.
fn columns(text: &str) -> Option<String> {
    let mut rows = text.lines();
    let header = rows.next()?.trim_end_matches(' ');
    let rule = rows.next()?.trim_end_matches(' ');
    if rule.len() > 4096
        || rule.len() != header.len()
        || !header.is_ascii()
        || !rule.bytes().all(|b| matches!(b, b' ' | b'-'))
    {
        return None;
    }
    static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new("-+").unwrap());
    let labels: Vec<_> = LABEL.find_iter(rule).collect();
    if labels.len() < 2
        || !header[..labels[0].start()].trim().is_empty()
        || labels.iter().any(|label| {
            let name = &header[label.range()];
            name.is_empty() || name.trim() != name
        })
    {
        return None;
    }
    let last = labels.last()?.start();
    let mut spaces = vec![true; last];
    let mut count = 0;
    for row in rows.clone() {
        if diagnostic(row) {
            continue;
        }
        // Blank separators or another ruler can introduce a different layout.
        if row.is_empty() || row.trim_end_matches(' ') == rule {
            return None;
        }
        // Byte offsets are reliable only before the first non-ASCII field.
        // A Unicode process name or group in the final field is unrestricted.
        for (space, byte) in spaces.iter_mut().zip(row.bytes()) {
            if !byte.is_ascii() {
                return None;
            }
            *space &= byte == b' ';
        }
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let mut cuts = Vec::new();
    for pair in labels.windows(2) {
        let gap = pair[0].end()..pair[1].start();
        if !header[gap.clone()].trim().is_empty() {
            return None;
        }
        let candidates = &spaces[gap.clone()];
        let start = candidates.iter().position(|&space| space)?;
        let end = candidates.iter().rposition(|&space| space)?;
        if candidates[start..=end].contains(&false) {
            return None;
        }
        cuts.push(gap.start + start);
    }
    let mut display = String::new();
    for row in std::iter::once(header).chain(rows) {
        if !display.is_empty() {
            display.push('\n');
        }
        if diagnostic(row) {
            display.push_str(row);
            continue;
        }
        let mut left = 0;
        for &cut in &cuts {
            display.push_str(row[left.min(row.len())..cut.min(row.len())].trim_matches(' '));
            display.push('\t');
            left = cut + 1;
        }
        display.push_str(row[left.min(row.len())..].trim_matches(' '));
        if display.len() >= text.len() {
            return None;
        }
    }
    Some(display)
}

// Select-Object with many properties defaults to blank-line-separated lists.
// Only pivot complete objects with exactly the same field names and order.
fn properties(text: &str) -> Option<String> {
    let mut objects = text.split("\n\n");
    let mut names = Vec::new();
    let mut values = Vec::new();
    for line in objects.next()?.lines() {
        let (key, value) = line.split_once(" : ")?;
        let name = key.trim_end();
        if name.is_empty() || names.contains(&name) || names.len() >= 128 || diagnostic(line) {
            return None;
        }
        names.push(name);
        values.push(value);
    }
    if names.len() < 2 || objects.clone().next().is_none() {
        return None;
    }
    let mut display = names.join("\t");
    display.push('\n');
    display.push_str(&values.join("\t"));
    for obj in objects {
        let mut lines = obj.lines();
        for (i, &name) in names.iter().enumerate() {
            let (key, value) = lines.next()?.split_once(" : ")?;
            if key.trim_end() != name {
                return None;
            }
            display.push(if i == 0 { '\n' } else { '\t' });
            display.push_str(value);
        }
        if lines.next().is_some() {
            return None;
        }
    }
    Some(display)
}

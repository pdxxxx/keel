use super::{Family, Kind, Numbered, bare_hit, log_prefix};
use std::collections::BTreeMap;

const MIN_SUFFIX_BYTES: usize = 16;
const MAX_SUFFIX_BYTES: usize = 256;
const MAX_BOUNDARIES: usize = 12;
const MAX_SUFFIXES: usize = 4096;

#[derive(Default)]
struct Hits<'input> {
    prefixes: [&'input str; 3],
    ends: Vec<usize>,
}

impl<'input> Hits<'input> {
    fn add(&mut self, prefix: &'input str, end: usize) {
        if !self.prefixes.contains(&prefix)
            && let Some(slot) = self.prefixes.iter_mut().find(|slot| slot.is_empty())
        {
            *slot = prefix;
        }
        self.ends.push(end);
    }
}

fn ordinary(text: &str) -> bool {
    if text.len() <= MIN_SUFFIX_BYTES || Family::OpsLog.kind(text) != Kind::Ordinary {
        return false;
    }
    let line = text.trim_start().to_ascii_lowercase();
    if log_prefix(&line)
        || line.starts_with(['+', '-', '{', '"', '✔', '✓', 'ℹ'])
        || matches!(
            line.as_bytes(),
            [b'1'..=b'5', b'0'..=b'9', b'0'..=b'9', b' ' | b'\t', ..]
        )
    {
        return false;
    }
    !line
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|word| {
            matches!(
                word,
                "test" | "tests" | "running" | "pass" | "passed" | "ok" | "proof"
            ) || matches!(
                word,
                "log" | "level" | "info" | "debug" | "trace" | "stdout" | "stderr"
            ) || matches!(word, "http" | "https" | "response" | "status")
        })
}

fn splits(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.rmatch_indices(['.', ' ', '(', ',', ':', '/'])
        .map(|(offset, _)| text.split_at(offset))
        .take_while(|(_, suffix)| suffix.len() <= MAX_SUFFIX_BYTES)
        .filter(|(_, suffix)| suffix.len() >= MIN_SUFFIX_BYTES)
        .take(MAX_BOUNDARIES)
        .take_while(|(_, suffix)| suffix.bytes().all(|byte| (b' '..=b'~').contains(&byte)))
        .filter(|(prefix, suffix)| {
            !prefix.trim().is_empty() && !prefix.ends_with('~') && !suffix.trim().is_empty()
        })
}

pub(super) fn factor(raw: &str) -> Option<String> {
    let mut groups = BTreeMap::<&str, Hits>::new();
    let mut offset = 0;
    let mut ending = "";
    for row in raw.split_inclusive('\n') {
        let record = Numbered::parse(row, false)?;
        if !record.suffix.starts_with(':')
            || bare_hit(record.text)
            || record.text.ends_with('~')
            || record.text.contains("[rg")
        {
            return None;
        }
        if offset == 0 {
            ending = record.ending;
        }
        offset += row.len();
        if !ordinary(record.text) {
            continue;
        }
        let end = offset - record.ending.len();
        for (prefix, suffix) in splits(record.text) {
            if groups.len() < MAX_SUFFIXES || groups.contains_key(suffix) {
                groups.entry(suffix).or_default().add(prefix, end);
            }
        }
    }
    let mut best = None;
    let mut most_saved = 0;
    for (suffix, hits) in groups {
        if hits.prefixes.contains(&"") {
            continue;
        }
        let count = hits.ends.len();
        let literal = serde_json::to_string(suffix).ok()?;
        let legend = format!("[rg ~ appends {literal} to {count} hits]{ending}");
        let saved = ((suffix.len() - 1) * count).saturating_sub(legend.len());
        if saved > most_saved {
            best = Some((suffix, legend, hits.ends));
            most_saved = saved;
        }
    }
    let (suffix, mut display, ends) = best?;
    display.reserve(raw.len() - most_saved - display.len());
    let mut start = 0;
    for end in ends {
        display.push_str(&raw[start..end - suffix.len()]);
        display.push('~');
        start = end;
    }
    display.push_str(&raw[start..]);
    Some(display)
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_INPUT_BYTES, Profile, factor_numbered, group_matches};
    use super::{MAX_SUFFIXES, factor};

    #[test]
    fn one_space_delimited_suffix_wins_by_total_savings() {
        let common = " with workspace settings";
        let longer = ".choose_an_alternate_workspace_configuration()";
        let mut raw = String::new();
        let mut expected = format!("[rg ~ appends \"{common}\" to 12 hits]\n");
        for number in 1..=12 {
            let prefix = format!("{number}:entry_{number}");
            raw.push_str(&format!("{prefix}{common}\n"));
            expected.push_str(&format!("{prefix}~\n"));
            if number % 4 == 0 {
                let other = format!("{}:alternate_{number}{longer}\n", number + 12);
                raw.push_str(&other);
                expected.push_str(&other);
            }
        }
        assert_eq!(factor(&raw).unwrap(), expected);
    }

    #[test]
    fn fewer_characters_cannot_displace_a_smaller_utf8_prefix() {
        let raw = (1..=16)
            .map(|line| format!("{line}:资源模块选择器({line}).abcdefghijklmno\n"))
            .collect::<String>();
        let prefix = factor_numbered(&raw, false, Profile::Balanced).unwrap();
        let suffix = factor(&raw).unwrap();
        assert!(suffix.chars().count() < prefix.chars().count());
        assert!(suffix.len() > prefix.len());
        assert_eq!(group_matches(&raw).unwrap(), prefix);
    }

    #[test]
    fn bounded_dictionary_keeps_late_matches_and_every_intervening_byte() {
        let suffix = ".finish_request(&workspace, options);";
        let mut raw = format!("1:alpha{suffix}\r\n");
        for line in 2..=MAX_SUFFIXES + 2 {
            raw.push_str(&format!("{line}:value_{line}.variation_{line:08}\n"));
        }
        raw.push_str(&format!("5001:beta{suffix}\n5002:gamma{suffix}\n5003:界"));
        raw.push_str(&".".repeat(MAX_INPUT_BYTES - raw.len()));
        let display = group_matches(&raw).unwrap();
        let legend = format!("[rg ~ appends \"{suffix}\" to 3 hits]\r\n");
        let restored = display.strip_prefix(&legend).unwrap().replace('~', suffix);
        assert_eq!(restored, raw);
        raw.push('.');
        assert!(group_matches(&raw).is_none());
    }
}

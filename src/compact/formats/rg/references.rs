use super::{
    Family, Kind, MAX_INPUT_BYTES, Numbered, bare_hit, continuation, hit_path, log_prefix,
    safe_text,
};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write;

const LEGEND: &str = "[rg @N=body defines; @N repeats body]";
const MAX_BODIES: usize = 4096;
const MAX_IDS: usize = 128;

struct Group {
    count: usize,
    id: Option<usize>,
}

fn hit(row: &str) -> Option<(&str, Numbered<'_>)> {
    let path = if row.starts_with(':') {
        ""
    } else {
        if continuation(row) {
            return None;
        }
        hit_path(row)?
    };
    let location = &row[path.len()..];
    if !location.starts_with(':') {
        return None;
    }
    let record = Numbered::parse(location, true)?;
    if bare_hit(record.text)
        || matches!(record.text.as_bytes(), [b'@', b'0'..=b'9', ..])
        || record.text.starts_with("[rg ")
    {
        return None;
    }
    Some((path, record))
}

fn ordinary(text: &str) -> bool {
    if text.len() < 14 || Family::OpsLog.kind(text) != Kind::Ordinary {
        return false;
    }
    let line = text.trim().to_ascii_lowercase();
    if line.is_empty() || log_prefix(&line) || line.contains(" level=") {
        return false;
    }
    if ["test ", "ok ", "✔", "✓", "running "]
        .iter()
        .any(|prefix| line.starts_with(prefix))
    {
        return false;
    }
    !line
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .any(|word| {
            matches!(
                word,
                "pass" | "passed" | "http" | "https" | "info" | "debug" | "trace"
            )
        })
}

pub(super) fn factor(body: &str, ending: &str) -> Option<String> {
    if body.len() > MAX_INPUT_BYTES || !matches!(ending, "\n" | "\r\n") || !safe_text(body) {
        return None;
    }
    let mut groups = HashMap::<&str, Group>::new();
    let mut first_path = None;
    let mut multiple_files = false;
    for row in body.split_inclusive('\n') {
        let (path, record) = hit(row)?;
        if first_path.is_none() {
            if path.is_empty() || record.ending != ending {
                return None;
            }
            first_path = Some(path);
        } else if !path.is_empty() && first_path != Some(path) {
            multiple_files = true;
        }
        let has_space = groups.len() < MAX_BODIES;
        match groups.entry(record.text) {
            Entry::Occupied(mut entry) => entry.get_mut().count += 1,
            Entry::Vacant(entry) if has_space && ordinary(record.text) => {
                entry.insert(Group { count: 1, id: None });
            }
            _ => {}
        }
    }
    if !multiple_files || !groups.values().any(|group| group.count > 1) {
        return None;
    }
    let mut output = String::with_capacity(body.len());
    output.push_str(LEGEND);
    output.push_str(ending);
    let mut next_id = 1usize;
    for row in body.split_inclusive('\n') {
        let (_, record) = hit(row)?;
        let Some(group) = groups.get_mut(record.text) else {
            output.push_str(row);
            continue;
        };
        let location = row.len() - record.text.len() - record.ending.len();
        output.push_str(&row[..location]);
        if let Some(id) = group.id {
            write!(output, "@{id}{}", record.ending).ok()?;
            continue;
        }
        if group.count > 1 && next_id <= MAX_IDS {
            let marker = next_id.ilog10() as usize + 2;
            let cost = marker * group.count + 1;
            if record.text.chars().count() * (group.count - 1) > cost {
                group.id = Some(next_id);
                write!(output, "@{next_id}=").ok()?;
                next_id += 1;
            }
        }
        output.push_str(&row[location..]);
    }
    (output.len() < body.len() && output.chars().count() < body.chars().count()).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::{LEGEND, MAX_BODIES, MAX_INPUT_BYTES, factor};

    const FIRST: &str = "    build_synthetic_handler_for_模块_with_local_arguments(input);  ";
    const SECOND: &str = "\treturn generated_standalone_component_with_alternate_fields(参数);";

    fn expand(output: &str) -> String {
        let (legend, body) = output.split_once('\n').unwrap();
        assert_eq!(legend.trim_end_matches('\r'), LEGEND);
        let mut definitions = Vec::new();
        let mut restored = String::new();
        for row in body.split_inclusive('\n') {
            let line = row.trim_end_matches(['\r', '\n']);
            if let Some((prefix, marker)) = line.split_once(":@") {
                restored.push_str(prefix);
                restored.push(':');
                if let Some((number, text)) = marker.split_once('=') {
                    assert_eq!(number.parse::<usize>().unwrap(), definitions.len() + 1);
                    definitions.push(text);
                    restored.push_str(text);
                } else {
                    let index = marker.parse::<usize>().unwrap() - 1;
                    restored.push_str(definitions[index]);
                }
                restored.push_str(&row[line.len()..]);
            } else {
                restored.push_str(row);
            }
        }
        restored
    }

    fn reduced(input: &str, ending: &str) -> String {
        let output = factor(input, ending).unwrap();
        assert!(output.len() < input.len());
        assert!(output.chars().count() < input.chars().count());
        assert_eq!(expand(&output), input);
        output
    }

    #[test]
    fn preserves_every_location_and_ending_across_distinct_files() {
        let mut input = String::new();
        let mut expected = format!("{LEGEND}\r\n");
        for index in 0..16 {
            let path = format!("src/components/handler{index}.rs");
            let ending = if index == 15 { "" } else { "\n" };
            input.push_str(&format!("{path}:0007:09:{FIRST}\r\n:14:{SECOND}{ending}"));
            if index == 0 {
                expected.push_str(&format!("{path}:0007:09:@1={FIRST}\r\n:14:@2={SECOND}\n"));
            } else {
                expected.push_str(&format!("{path}:0007:09:@1\r\n:14:@2{ending}"));
            }
        }
        let output = reduced(&input, "\r\n");
        assert_eq!(output, expected);
        println!(
            "reference body bytes {} -> {}, chars {} -> {}",
            input.len(),
            output.len(),
            input.chars().count(),
            output.chars().count()
        );
    }

    #[test]
    fn standalone_hits_keep_full_paths_columns_and_exact_text() {
        let input = format!(
            "C:\\folder path\\first.rs:01:08:{FIRST}\n./other.rs:14:0003:{FIRST} \n模块.rs:7:0005:{FIRST}"
        );
        let output = reduced(&input, "\n");
        assert_eq!(
            output,
            format!(
                "{LEGEND}\nC:\\folder path\\first.rs:01:08:@1={FIRST}\n./other.rs:14:0003:{FIRST} \n模块.rs:7:0005:@1"
            )
        );
    }

    #[test]
    fn first_definition_order_survives_reversed_repeats_and_unicode_variants() {
        let input = format!(
            "src/first.rs:1:{FIRST}é\nsrc/second.rs:2:09:{SECOND}\n:03:{FIRST}e\u{301}\nsrc/third.rs:4:{SECOND}\n:05:1:{FIRST}é\n"
        );
        let expected = format!(
            "{LEGEND}\nsrc/first.rs:1:@1={FIRST}é\nsrc/second.rs:2:09:@2={SECOND}\n:03:{FIRST}e\u{301}\nsrc/third.rs:4:@2\n:05:1:@1\n"
        );
        assert_eq!(reduced(&input, "\n"), expected);
    }

    #[test]
    fn protected_messages_stay_literal_alongside_ordinary_references() {
        for text in [
            "warning: synthetic settings",
            "SKIP synthetic case",
            "EXECUTED synthetic case",
            "test result: ok. 10 passed",
            "test namespace::alpha ... ok",
            "✓ suite (12 tests) 42ms",
            "100% tests passed, 0 tests remaining",
            "command exited with code 17",
            "failure: synthetic timeout",
            "HTTP/2 200 request finished",
            "GET /endpoint success",
            "503 service offline",
            "2026-01-01 dummy trace",
            "  DEBUG descriptive detail",
            "INFO: synthetic record with details",
            "running 22 tests in parallel",
            "PASS synthetic service package",
            "[worker] ordinary looking message",
            "警告：重复的消息必须保持不变",
        ] {
            let input = format!(
                "first.rs:1:{text}\nfirst.rs:2:{FIRST}\nsecond.rs:3:{text}\nsecond.rs:4:{FIRST}\n"
            );
            let output = reduced(&input, "\n");
            assert!(output.contains(&format!("first.rs:1:{text}\n")));
            assert!(output.contains(&format!("second.rs:3:{text}\n")));
            assert!(output.ends_with("second.rs:4:@1\n"));
        }
    }

    #[test]
    fn rejects_collisions_ambiguous_locations_and_unsafe_blocks() {
        let hits = format!("a.rs:1:{FIRST}\nb.rs:2:{FIRST}\n");
        for invalid in [
            "a.rs:3:@1",
            "a.rs:3:8:@0042=warning: protected",
            ":3:@9suffix",
            "a.rs:4:[rg next 2: = repeats previous text]",
            "[rg repeated]",
            "--",
            "a.rs-3-context",
            "-3-context",
            "-12-name.rs:3:hit",
            "1:bare hit",
            "a.rs:0:zero",
            ":0:zero",
            "a.rs:1:0:column",
            ":1:8:9:ambiguous",
            "a.rs:18446744073709551616:overflow",
            ":1:18446744073709551616:overflow",
            "not_a_path:1:hit",
            "warning: synthetic message",
            "a.rs:1:binary\0",
            "a.rs:1:\u{1b}[31munsafe",
            "a.rs:1:broken\rreturn",
            "",
        ] {
            assert!(
                factor(&format!("{hits}{invalid}\n"), "\n").is_none(),
                "{invalid:?}"
            );
        }
        assert!(factor(&format!(":3:orphan\n{hits}"), "\n").is_none());
        assert!(factor(&hits.replace("b.rs", "a.rs"), "\n").is_none());
        assert!(factor(&hits, "\r\n").is_none());
        assert!(factor(&hits, "").is_none());
    }

    #[test]
    fn excludes_unprofitable_groups_and_includes_all_legend_costs() {
        let short = "界".repeat(5);
        let pair = format!("a.rs:1:{short}\nb.rs:2:{short}\n");
        let input = format!("{pair}c.rs:3:{FIRST}\nd.rs:4:{FIRST}\n");
        let output = reduced(&input, "\n");
        assert!(output.contains(&pair));
        assert!(output.ends_with("d.rs:4:@1\n"));
        for text in ["x".repeat(LEGEND.len() + 6), "界".repeat(20)] {
            assert!(factor(&format!("a.rs:1:{text}\nb.rs:1:{text}\n"), "\n").is_none());
        }
    }

    #[test]
    fn caps_ids_and_dictionary_without_losing_late_records() {
        let mut input = String::new();
        for index in 1..=MAX_BODIES {
            input.push_str(&format!("file{index}.rs:1:standalone component_{index}\n"));
        }
        let late = format!("next.rs:130:{SECOND}\nother.rs:1:{SECOND}\n");
        input.push_str(&late);
        assert!(factor(&input, "\n").is_none());
        for index in 1..=129 {
            input.push_str(&format!("next.rs:{index}:standalone component_{index}\n"));
        }
        let output = reduced(&input, "\n");
        assert!(output.contains("next.rs:128:@128\nnext.rs:129:standalone component_129\n"));
        assert!(output.contains(&late));
        assert!(!output.contains("@129"));
        assert!(factor(&format!("{input}last.rs:1:08:@1"), "\n").is_none());
        input.push_str("other.rs:2:");
        input.push_str(&"z".repeat(MAX_INPUT_BYTES - input.len()));
        reduced(&input, "\n");
        input.push('z');
        assert!(factor(&input, "\n").is_none());
    }
}

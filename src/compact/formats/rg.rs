use std::collections::HashSet;

const MAX_INPUT_BYTES: usize = 256 * 1024;
const MAX_CONTEXT_CANDIDATES: usize = 8;
const MARKER: &str = "[rg :N: -N- = same path]";

pub(super) fn group_matches(raw: &str) -> Option<String> {
    if raw.len() > MAX_INPUT_BYTES || !safe_text(raw) {
        return None;
    }
    let paths: HashSet<&str> = raw.split_inclusive('\n').filter_map(hit_path).collect();
    if paths.is_empty() {
        return None;
    }
    let mut body = String::with_capacity(raw.len());
    let mut previous_path = None;
    let mut seen_hit = false;
    let mut grouped = false;
    for line in raw.split_inclusive('\n') {
        if continuation(line) {
            return None;
        }
        let hit = hit_path(line);
        let context = context_path(line, &paths);
        let record = match (hit, context) {
            (Some(path), Context::Absent) => Some((path, true)),
            (None, Context::Unique(path)) => Some((path, false)),
            _ => None,
        };
        if let Some((path, is_hit)) = record {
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
    if !grouped {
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
    let result = format!("{MARKER}{ending}{body}");
    (result.len() < raw.len() && result.chars().count() < raw.chars().count()).then_some(result)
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

fn hit_path(line: &str) -> Option<&str> {
    let offset = if matches!(
        line.as_bytes(),
        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
    ) {
        2
    } else {
        0
    };
    let location = line[offset..].find(':')? + offset;
    let path = &line[..location];
    if path.len() <= offset
        || path.trim() != path
        || !path.contains(['/', '\\', '.'])
        || path.contains(['{', '}', '[', ']', '"', '\n', '\r', '\t'])
        || path.chars().all(|character| character == '.')
    {
        return None;
    }
    let suffix = &line[location + 1..];
    let number_end = suffix.bytes().take_while(u8::is_ascii_digit).count();
    (number_end > 0
        && suffix.as_bytes().get(number_end) == Some(&b':')
        && suffix[..number_end].parse::<u64>().is_ok())
    .then_some(path)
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

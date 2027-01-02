//! Source displays are recoverable by the original file and line number. Keep
//! the recognizer, reducer and transcript reader on the same two field parsers.
use super::{CompactConfig, Output, is_proof_or_critical};
use regex::Regex;
use std::sync::LazyLock;

pub(crate) fn source_path(path: &str) -> bool {
    const EXTENSIONS: &[&str] = &[
        "rs", "py", "pyi", "js", "ts", "jsx", "tsx", "mjs", "cjs", "mts", "cts", "go", "c", "cc",
        "cpp", "cxx", "h", "hpp", "cs", "fs", "java", "kt", "swift", "rb", "php", "scala", "vue",
        "svelte", "html", "css", "scss", "sh", "bash", "ps1", "psm1", "sql", "lua", "dart", "zig",
        "proto", "toml", "md",
    ];
    let local = match path.as_bytes() {
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic() => &path[3..],
        _ => path,
    };
    if local.is_empty()
        || local.starts_with(['-', ' ', '\\'])
        || local.starts_with("//")
        || !local
            .chars()
            .all(|c| c.is_alphanumeric() || "_./\\-+@ ".contains(c))
        || local.split(['/', '\\']).any(|s| s == "..")
    {
        return false;
    }
    let path = local.to_ascii_lowercase().replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or_default();
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    if matches!(stem, "con" | "nul" | "prn" | "aux")
        || matches!(
            stem.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
        || ["/dev/", "/proc/", "/sys/"]
            .iter()
            .any(|p| path.starts_with(p))
    {
        return false;
    }
    matches!(name, "makefile" | "dockerfile" | "cmakelists.txt")
        || name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| EXTENSIONS.contains(&ext))
}

pub(crate) fn header(row: &str) -> Option<&str> {
    let row = row.trim_matches([' ', '\t']);
    let path = [
        ("==== ", " ===="),
        ("=== ", " ==="),
        ("== ", " =="),
        ("--- ", " ---"),
        ("### ", ""),
        ("File: ", ""),
    ]
    .iter()
    .find_map(|(left, right)| row.strip_prefix(left)?.strip_suffix(right))
    .unwrap_or(row);
    (numbered_line(row).is_none() && source_path(path)).then_some(path)
}

pub(crate) fn numbered_line(row: &str) -> Option<(usize, &str)> {
    let row = row.trim_start_matches(' ');
    let digits = row.bytes().take_while(u8::is_ascii_digit).count();
    let n = row[..digits].parse::<usize>().ok()?;
    let text = row[digits..].strip_prefix([' ', '\t', ':', '|'])?;
    (n > 0).then_some((n, text))
}

fn declaration(text: &str) -> bool {
    static SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?-u)^(?:(?:pub(?:\([a-zA-Z0-9_: ]+\))?|public|private|protected|internal|export|default|",
            r"static|abstract|override|final|async|unsafe|extern(?: +\x22C\x22)?|inline|declare) +)*",
            r"(?:(?:fn|func|function|def|class|interface|struct|enum|trait|impl|type|mod|",
            r"union|record|namespace|macro_rules|const fn)\b|(?:const|let|var) +(?u:.*)=>|",
            r"[a-zA-Z_][\w:<>,*&]* +[a-zA-Z_]\w*\s*\()",
        )).unwrap()
    });
    SIGNATURE.is_match(text.trim_start())
}

struct Row<'a> {
    n: usize,
    raw: &'a str,
    body: &'a str,
}

// A gap can be a deliberately selected range. Never invent a range across
// it, or use the entire budget on the first file / first range.
fn sample(span: &[Row<'_>], budget: usize, out: &mut Output) {
    let mut start = None;
    let mut signature = false;
    for (i, row) in span.iter().enumerate() {
        let text = row.body.trim();
        let declared = declaration(text);
        let keep = i < budget.div_ceil(2)
            || span.len() - i <= budget / 2
            || declared
            || signature
            || is_proof_or_critical(text)
            || text.contains("assert_eq!")
            || text.contains("assert_ne!");
        // A visibility modifier such as pub(crate) can end before the
        // parameter list even begins.
        let parameters = text.rsplit_once('(').map(|(_, rest)| rest);
        signature = (signature || declared && parameters.is_some())
            && !parameters.unwrap_or(text).contains([')', '{', ';']);
        if !keep {
            start.get_or_insert(i);
            continue;
        }
        if let Some(first) = start.take() {
            let count = i - first;
            let marker = format!(
                "[... {count} lines omitted ({}-{}) ...]",
                span[first].n,
                row.n - 1
            );
            if count > 1 && marker.len() < span[first..i].iter().map(|r| r.raw.len() + 1).sum() {
                out.push(marker);
                out.omitted += count;
            } else {
                for saved in &span[first..i] {
                    out.push(saved.raw);
                }
            }
        }
        out.push(row.raw);
    }
}

pub(super) fn source(text: &str, config: &CompactConfig) -> Output {
    let mut out = Output::default();
    let files = text.lines().filter(|s| header(s).is_some()).count();
    if files == 0 || text.lines().nth(200_000).is_some() {
        return out;
    }
    let mut input = text.lines().peekable();
    while let Some(head) = input.next() {
        if head.trim().is_empty() {
            out.push(head);
            continue;
        }
        if header(head).is_none() {
            return Output::default();
        }
        out.push(head);
        let mut rows = Vec::new();
        let mut last = 0;
        let mut ranges = 0;
        let mut separator = None;
        while let Some(&raw) = input.peek() {
            let Some((n, body)) = numbered_line(raw) else {
                break;
            };
            let sep = raw.as_bytes()[raw.len() - body.len() - 1];
            if n <= last || separator.replace(sep).is_some_and(|prev| prev != sep) {
                return Output::default();
            }
            if last == 0 || n - last > 1 {
                ranges += 1;
            }
            last = n;
            rows.push(Row { n, raw, body });
            input.next();
        }
        if ranges == 0 {
            return Output::default();
        }
        let budget = (config.max_generic_lines / files / ranges).max(2);
        for span in rows.chunk_by(|a, b| b.n - a.n == 1) {
            sample(span, budget, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::{Family, filters::pipeline};

    #[test]
    fn numbered_headers_and_positive_line_numbers_are_unambiguous() {
        for row in [
            "src/main.rs",
            "== src/main.rs ==",
            "=== src/main.rs ===",
            "==== src/main.rs ====",
            "--- src/main.rs ---",
            "### src/main.rs",
            "File: src/main.rs",
        ] {
            assert_eq!(header(row), Some("src/main.rs"));
        }
        for path in [
            r"C:\Work dir\模块\lib.rs",
            "tests/separate file.ts",
            "./src/c.cpp",
        ] {
            assert_eq!(header(path), Some(path));
        }
        for row in ["22 body", "  0022:body", "22\tbody", "22|body"] {
            assert_eq!(numbered_line(row), Some((22, "body")));
        }
        for invalid in [
            "0 invalid",
            "-1 b",
            "1abc",
            "+1 b",
            ":4",
            "12",
            "9999999999999999999999999 x",
        ] {
            assert_eq!(numbered_line(invalid), None);
        }
        for invalid in [
            "file.json",
            "file.tsv",
            "http://local/test.rs",
            "21 main.rs",
            "== file.rs ===",
            "file",
        ] {
            assert_eq!(header(invalid), None);
        }
    }

    #[test]
    fn numbered_ranges_budget_files_independently_and_preserve_evidence() {
        let mut raw = String::new();
        for (head, sep) in [("src/main.rs", " "), ("=== src/lib.rs ===", ": ")] {
            raw.push_str(&format!("{head}\r\n"));
            for i in (1..=80).chain(501..=580) {
                let body = match i {
                    35 => "pub(crate) async fn handle(",
                    36 => "    value: &str,",
                    37 => ") -> Result<()> {",
                    52 => "    // error[E0001]: 调用失败",
                    63 => "    assert_eq!(count, 7);",
                    550 => "impl<'a> Handler<'a> {",
                    _ => "    process_next_entry();",
                };
                raw.push_str(&format!("{i}{sep}{body}\r\n"));
            }
            raw.push_str("\r\n");
        }
        let out = pipeline(
            Family::Log,
            "numbered-source",
            &raw,
            &CompactConfig::default(),
        );
        assert!(out.applied && out.truncated);
        assert_eq!(out.omitted_lines, 320 - (4 * 8 + 2 * 6));
        assert!(out.display.len() < raw.len() / 3);
        for part in [
            "src/main.rs\r\n",
            "=== src/lib.rs ===\r\n",
            "1     process_next_entry();",
            "80:     process_next_entry();",
            "501     process_next_entry();",
            "580:     process_next_entry();",
            "35 pub(crate) async fn handle(",
            "36:     value: &str,",
            "37 ) -> Result<()> {",
            "52:     // error[E0001]: 调用失败",
            "63     assert_eq!",
            "550: impl<'a>",
            "lines omitted (505-549)",
        ] {
            assert!(out.display.contains(part), "{part}\n{}", out.display);
        }
        assert!(!out.display.replace("\r\n", "").contains(['\r', '\n']));
    }

    #[test]
    fn numbered_source_keeps_machine_or_ambiguous_output_byte_exact() {
        let rows = (1..=90)
            .map(|i| format!("{i}     value({i});\n"))
            .collect::<String>();
        let source = format!("src/a.py\n{rows}");
        for raw in [
            rows.clone(),
            format!("file.jsonl\n{rows}"),
            format!("file.csv\n{rows}"),
            format!("{{\"path\":\"src/a.py\"}}\n{rows}"),
            format!("{source}91\tvalue\n"),
            format!("{source}90 duplicate\n"),
            format!("{source}3 overlap\n"),
            format!("{source}src/b.py\n"),
            format!("{source}unrelated output\n"),
            format!("{source}0 zero\n"),
            format!("{source}... wrapped line\n"),
            format!("{source}91 \0 bytes\n"),
            format!("{source}91 \x1b[32mfoo\n"),
            format!("{source}91 bad\r\n"),
            format!("{source}91 control\rreturn\n"),
        ] {
            let out = pipeline(
                Family::Log,
                "numbered-source",
                &raw,
                &CompactConfig::default(),
            );
            assert!(!out.applied);
            assert_eq!(out.display, raw);
        }
    }
}

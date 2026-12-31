const MATCH: &str = "return queue.pending_for_worker(task_id);";
const FILE: &str = r"C:\synthetic workspace\search-32\模块 12-34.rs";
const DIR: &str = "services/shared/components/dispatch/";
const MODULE: &str = "example.invalid/team/project/internal/";
enum Source {
    Filter(&'static str),
    Native(&'static str, &'static [&'static str]),
}

struct Case {
    name: &'static str,
    family: &'static str,
    source: Source,
    input: String,
    check: fn(&str, &str) -> bool,
}

fn exact(input: &str, output: &str) -> bool {
    output == input
}

fn ordered<'text>(output: &str, details: impl IntoIterator<Item = &'text str>) -> bool {
    let mut remaining = output;
    details.into_iter().all(|detail| {
        if let Some((_, rest)) = remaining.split_once(detail) {
            remaining = rest;
            true
        } else {
            false
        }
    })
}

fn numbered() -> String {
    (101..=132)
        .map(|line| format!("{line}:{MATCH}\n"))
        .collect()
}

fn preserves_numbered(input: &str, output: &str) -> bool {
    if output == input {
        return true;
    }
    let mut alias = None;
    let mut references = 0;
    for row in output.lines() {
        if let Some((line, text)) = row.split_once(':')
            && line.parse::<usize>().is_ok()
            && text != MATCH
        {
            if text.is_empty() || alias.is_some_and(|known| known != text) {
                return false;
            }
            alias = Some(text);
            references += 1;
        }
    }
    if let Some(alias) = alias
        && !output
            .lines()
            .any(|line| line.contains(alias) && mentions(line, references))
    {
        return false;
    }
    let locations = regex::Regex::new(
        r"(?-u:\b)([0-9]{3})(?:[ \t]*(?:[-–…]|\.\.[.=]?)[ \t]*([0-9]{3}))?(?-u:\b)",
    )
    .unwrap();
    let mut next = 101;
    for record in locations.captures_iter(output) {
        let start = record[1].parse::<usize>().unwrap();
        let end = record
            .get(2)
            .map_or(start, |last| last.as_str().parse().unwrap());
        if start != next || end < start || end > 132 {
            return false;
        }
        next = end + 1;
    }
    next == 133 && output.contains(MATCH)
}

fn mentions(record: &str, count: usize) -> bool {
    record
        .split(|symbol: char| !symbol.is_ascii_digit())
        .any(|number| number.parse::<usize>() == Ok(count))
}

fn distinct() -> String {
    (0..16)
        .map(|index| format!("{}:17:match unit-{index:02} 界\n", 311 + index * 3))
        .collect()
}

fn restores_distinct(input: &str, output: &str) -> bool {
    let mut restored = String::new();
    let mut records = output.split_inclusive('\n').peekable();
    while let Some(record) = records.next() {
        if record.contains(":17:") {
            restored.push_str(record);
            continue;
        }
        let Some((_, body)) = records.peek().and_then(|row| row.split_once(":17:")) else {
            return false;
        };
        let Some((symbol, _)) = body.split_once("unit-") else {
            return false;
        };
        if symbol.is_empty() || !record.contains(symbol) || !record.contains("\"match \"") {
            return false;
        }
        let key = format!(":17:{symbol}");
        let mut count = 0;
        while let Some(row) = records.next_if(|row| row.contains(&key)) {
            restored.push_str(&row.replacen(&key, ":17:match ", 1));
            count += 1;
        }
        if !mentions(record, count) {
            return false;
        }
    }
    exact(input, &restored)
}

fn context() -> String {
    (0..8)
        .map(|group| {
            let line = 200 + group * 10;
            format!(
                "{FILE}-{line}-before {group} 文\r\n{FILE}:{}:19:hit {group} 🦀\r\n{FILE}-{}-after {group}\r\n",
                line + 1,
                line + 2
            )
        })
        .collect::<Vec<_>>()
        .join("--\r\n")
}

fn preserves_context(input: &str, output: &str) -> bool {
    let Some(position) = output.find(FILE) else {
        return false;
    };
    ordered(
        &output[position..],
        input.lines().map(|line| line.trim_start_matches(FILE)),
    ) && output.lines().filter(|line| *line == "--").count() == 7
}

fn status() -> String {
    let mut input = "## topic...origin/topic [ahead 2, behind 1]\n".to_owned();
    for (index, code) in [
        "M ", " M", "MM", "A ", " D", "UU", "AA", "DD", "AU", "UD", "UA", "DU", "??",
    ]
    .into_iter()
    .cycle()
    .take(26)
    .enumerate()
    {
        input.push_str(&format!("{code} {DIR}unit-{index:02}.rs\n"));
    }
    input + "R  \"old name.rs\" -> \"new name.rs\"\nRM from.rs -> to.rs\n"
}

fn preserves_status(input: &str, output: &str) -> bool {
    let mut lines = output.lines();
    ordered(output, [DIR, "unit-00.rs"])
        && input.lines().all(|record| {
            let short = record.replace(DIR, "");
            lines.any(|line| line == record || line == short)
        })
}

fn diff() -> String {
    format!(
        "diff --git a/{DIR}queue.rs b/{DIR}queue.rs\nindex a234567..c234567 100644\n--- a/{DIR}queue.rs\n+++ b/{DIR}queue.rs\n\
@@ -18,7 +18,8 @@ fn advance() {{\n context.start();\n let ready = check();\n if ready {{\n-    emit(old);\n+    emit(new);\n+    count(\"界\");\n }}\n flush();\n finish();\n\
@@ -62,5 +63,4 @@ fn close() {{\n let mut state = open();\n-    state.retry();\n-    state.retry();\n+    state.fail();  \n state.save();\n }}\n"
    )
}

fn preserves_diff(input: &str, output: &str) -> bool {
    let (header, hunks) = input.split_once("@@").unwrap();
    let Some((shown, changes)) = output.split_once("@@") else {
        return false;
    };
    shown.contains(&format!("{DIR}queue.rs"))
        && shown.contains(header.lines().nth(1).unwrap())
        && hunks.lines().eq(changes.lines())
}

fn diffstat() -> String {
    format!(
        " {DIR}queue.rs | 7 ++++---\n {DIR}clock.rs | 2 ++\n {DIR}state.rs | 3 +--\n image.bin | Bin 80 -> 120 bytes\n 4 files changed, 7 insertions(+), 5 deletions(-)\nwarning: line endings may change\nwarning: line endings may change\n"
    )
}

fn grouped_rows(input: &str, output: &str, prefix: &str, replacement: &str) -> bool {
    let mut lines = output.lines();
    input.lines().all(|record| {
        let short = record.replace(prefix, replacement);
        lines.any(|line| {
            let words = line.split_whitespace();
            words.clone().eq(record.split_whitespace()) || words.eq(short.split_whitespace())
        })
    })
}

fn preserves_stat(input: &str, output: &str) -> bool {
    let counted_bar = regex::Regex::new(r"([+-])\*([1-7])(?-u:\b)").unwrap();
    let expanded = counted_bar.replace_all(output, |bar: &regex::Captures<'_>| {
        bar[1].repeat(bar[2].parse().unwrap())
    });
    ordered(output, [DIR, "queue.rs"]) && grouped_rows(input, &expanded, DIR, "")
}

fn packages() -> String {
    let mut input = String::new();
    for index in 0..18 {
        let (status, result) = match index % 3 {
            0 => ("ok  ", format!("0.{:03}s", index + 12)),
            1 => ("ok  ", "(cached)".to_owned()),
            _ => ("?   ", "[no test files]".to_owned()),
        };
        input.push_str(&format!("{status}\t{MODULE}pkg{index:02}\t{result}\n"));
    }
    input
        + "--- FAIL: TestQueue (0.03s)\n    queue_test.go:37: want 4, got 5\nFAIL\texample.invalid/team/project/internal/queue\t0.131s\nFAIL\n"
}

fn preserves_packages(input: &str, output: &str) -> bool {
    ordered(output, [MODULE, "pkg00"]) && grouped_rows(input, output, MODULE, "./")
}

fn operations() -> String {
    let routine = (0..30)
        .map(|second| format!("api | 2026-12-27T12:00:{second:02}Z INFO request completed\n"))
        .collect::<String>();
    routine
        + "api | INFO request id=113 duration=18ms\napi | INFO request id=114 duration=27ms\nworker | ERROR queue full task=417\nworker | ERROR queue full task=417\napi | HTTP 503 retry=2\n错误：读取失败\n错误：读取失败\n  at queue.rs:51:12\nEXECUTED 8 local checks\nSKIP 2 unavailable targets\ntest result: FAILED. 7 passed; 1 failed; 2 ignored\n"
}

fn preserves_operations(input: &str, output: &str) -> bool {
    let lines = input.lines().collect::<Vec<_>>();
    input == output
        || (ordered(
            output,
            [lines[0]].into_iter().chain(lines[29..].iter().copied()),
        ) && output
            .lines()
            .any(|line| !line.contains("T12:00:") && mentions(line, 28)))
}

fn corpus() -> Vec<Case> {
    use Source::{Filter, Native};
    let ambiguous = "12-bare before\n13:17:hit\n14-bare after\n--\nfile:12:payload:34:ambiguous\nfile-13-context:22:ambiguous\n";
    let split = format!("{}🦀尾\r\nerror: final 界", "x".repeat(8191));
    vec![
        Case {
            name: "numbered-repeat",
            family: "rg",
            source: Filter("rg"),
            input: numbered(),
            check: preserves_numbered,
        },
        Case {
            name: "numbered-distinct",
            family: "rg",
            source: Filter("rg"),
            input: distinct(),
            check: restores_distinct,
        },
        Case {
            name: "context",
            family: "rg",
            source: Filter("rg"),
            input: context(),
            check: preserves_context,
        },
        Case {
            name: "ambiguous",
            family: "rg",
            source: Filter("rg"),
            input: ambiguous.into(),
            check: exact,
        },
        Case {
            name: "xy",
            family: "git-status",
            source: Filter("git-status"),
            input: status(),
            check: preserves_status,
        },
        Case {
            name: "patch",
            family: "git-diff",
            source: Filter("git-diff"),
            input: diff(),
            check: preserves_diff,
        },
        Case {
            name: "stat",
            family: "git-diff",
            source: Filter("git-diff"),
            input: diffstat(),
            check: preserves_stat,
        },
        Case {
            name: "packages",
            family: "go",
            source: Native("go", &["test", "./..."]),
            input: packages(),
            check: preserves_packages,
        },
        Case {
            name: "services",
            family: "operations",
            source: Native("docker", &["logs", "--tail", "80", "api"]),
            input: operations(),
            check: preserves_operations,
        },
        Case {
            name: "tiny",
            family: "log",
            source: Filter("log"),
            input: "短\n短\n".into(),
            check: exact,
        },
        Case {
            name: "split",
            family: "log",
            source: Filter("log"),
            input: split,
            check: exact,
        },
        Case {
            name: "unknown",
            family: "fallback",
            source: Filter("unrecognized"),
            input: "ordinary progress\n".repeat(22),
            check: exact,
        },
        Case {
            name: "ndjson",
            family: "machine",
            source: Filter("log"),
            input: "{\"event\":\"界\"}\r\n".repeat(28),
            check: exact,
        },
        Case {
            name: "nul",
            family: "machine",
            source: Filter("rg"),
            input: "source.rs\0match\0".repeat(12),
            check: exact,
        },
        Case {
            name: "argv-json",
            family: "machine",
            source: Native("rg", &["--json", "hit", "."]),
            input: context(),
            check: exact,
        },
    ]
}

#[test]
fn evidence_checks_reject_dropped_or_changed_records() {
    let input = numbered();
    assert!(preserves_numbered(&input, &format!("101-132:{MATCH}\n")));
    assert!(!preserves_numbered(
        &input,
        &input.replacen(MATCH, "wrong", 1)
    ));
    assert!(!preserves_numbered(
        &input,
        &format!("101-112,114-132:{MATCH}\n")
    ));
    assert!(!preserves_numbered(&input, "101-132:other\n"));
    let distinct = distinct();
    let factored = format!(
        "16 rows, ~ means \"match \"\n{}",
        distinct.replace("match ", "~")
    );
    assert!(restores_distinct(&distinct, &factored));
    assert!(!restores_distinct(
        &distinct,
        &factored.replacen("16", "15", 1)
    ));
    assert!(!restores_distinct(
        &distinct,
        &factored.replace("314:17:", "314:18:")
    ));
    for (check, input, original, altered) in [
        (
            preserves_context as fn(&str, &str) -> bool,
            context(),
            ":201:19:",
            ":201:18:",
        ),
        (preserves_status, status(), "UU ", " M "),
        (preserves_diff, diff(), "-    state.retry();\n", ""),
        (preserves_stat, diffstat(), "5 deletions", "6 deletions"),
        (preserves_packages, packages(), "0.012s", "0.013s"),
        (preserves_operations, operations(), "错误：读取失败\n", ""),
    ] {
        assert!(
            !check(&input, &input.replacen(original, altered, 1)),
            "{original}"
        );
    }
}

#[test]
fn bounded_formatter_keeps_source_evidence() {
    for case in corpus() {
        let family = match case.source {
            Source::Filter(format) => super::Family::named(format),
            Source::Native(tool, args) => {
                super::Family::for_gate(&format!("{tool} {}", args.join(" ")))
            }
        };
        for profile in [super::Profile::Balanced, super::Profile::Aggressive] {
            let mut bytes = Vec::new();
            if family == super::Family::Generic {
                bytes.extend_from_slice(case.input.as_bytes());
            } else {
                super::transfer(
                    case.input.as_bytes(),
                    &mut bytes,
                    family,
                    false,
                    super::Stream::default(),
                    profile,
                )
                .unwrap();
            }
            let output = String::from_utf8(bytes).unwrap();
            assert!(
                (case.check)(&case.input, &output),
                "{} / {}",
                case.family,
                case.name
            );
            assert!(
                output.len() <= case.input.len()
                    && output.chars().count() <= case.input.chars().count()
            );
        }
    }
}

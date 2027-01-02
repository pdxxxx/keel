use super::{CompactConfig, Output, is_proof_or_critical, truncate_line};
use crate::compact::formats::rg;
use regex::Regex;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    sync::LazyLock,
};

pub(super) fn search(text: &str, c: &CompactConfig) -> Output {
    with_statistics(text, |records| matches(records, c))
}

// rg --stats appends a separate paragraph. Keep the footer in place and
// outside both budgets, even if a display stage selected only part of it.
fn with_statistics(text: &str, render: impl FnOnce(&str) -> Output) -> Output {
    let Some((records, stats)) = text.rsplit_once("\n\n") else {
        return render(text);
    };
    let mut rows = stats.lines();
    let mut count = |suffix: &str| {
        rows.next()
            .and_then(|row| row.strip_suffix(suffix))
            .is_some_and(|n| n.parse::<u64>().is_ok())
    };
    if !count(" matches") || !count(" matched lines") {
        return render(text);
    }
    let mut out = render(records);
    if !out.lines.is_empty() {
        out.push("");
        out.push(stats.strip_suffix('\n').unwrap_or(stats));
    }
    out
}

fn matches(text: &str, c: &CompactConfig) -> Output {
    let mut out = Output::default();
    let mut counts = HashMap::new();
    let mut active = None;
    let mut previous = None;
    let mut more = 0;
    let mut total = 0;
    let mut overflow = 0;
    let mut extra_files = HashSet::new();
    let mut rows = text.lines().peekable();
    while let Some(row) = rows.next() {
        let prior = previous.replace(row);
        let hit = rg::plain_hit(row).filter(|hit| {
            counts.contains_key(hit.path) || hit.confirmed([prior, rows.peek().copied()])
        });
        if hit.is_none() && !row.starts_with("rg: ") && !row.starts_with("grep: ") {
            // Even the last row may reveal a context group. Never apply the
            // match budget to a selected slice of source code.
            let mut context = Output::default();
            if let Some(mut display) = rg::context_view(text) {
                if display.ends_with('\n') {
                    display.pop();
                }
                context.push(display);
            }
            return context;
        }

        // Line numbers (including 5xx) and source identifiers aren't errors.
        // Keep actual diagnostics and execution evidence in their original slot.
        let ordinary = hit.filter(|h| !super::proof(h.message) && rg::can_share_path(h.message));
        if active != ordinary.map(|h| h.path) && more > 0 {
            out.push(format!("  ... (+{more} more in file)"));
            more = 0;
        }
        let Some(rg::Hit {
            path, number, body, ..
        }) = ordinary
        else {
            active = None;
            out.push(row);
            continue;
        };
        if prior == Some(row) {
            out.omitted += 1;
            continue;
        }
        if total >= c.max_rg_total {
            overflow += 1;
            out.omitted += 1;
            if !counts.contains_key(path) {
                extra_files.insert(path);
            }
            continue;
        }
        if active.replace(path) != Some(path) && !path.is_empty() {
            out.push(path);
        }
        let count = counts.entry(path).or_insert(0);
        if *count >= c.max_rg_per_file {
            more += 1;
            out.omitted += 1;
            continue;
        }
        let body = truncate_line(body.trim(), c.max_line_chars);
        out.clipped |= matches!(body, Cow::Owned(_));
        out.push(format!("L{number}: {body}"));
        *count += 1;
        total += 1;
    }
    if more > 0 {
        out.push(format!("  ... (+{more} more in file)"));
    }
    if overflow > 0 {
        out.push(format!(
            "[+{overflow} matches across {} more files omitted]",
            extra_files.len()
        ));
    }
    out
}

fn entry(row: &str) -> (&str, bool) {
    // ls -lai, GNU long-iso, PowerShell's Mode/LastWriteTime/Length, cmd dir.
    static LONG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^(?:[0-9]+[ \t]+)?([d-])[rwxstST-]{9}[+@.]?[ \t]+[0-9]+[ \t]+[^ \t]+[ \t]+[^ \t]+[ \t]+[^ \t]+[ \t]+",
        r"(?:[^ \t]+[ \t]+[0-9]+[ \t]+|[0-9-]+[ \t]+)[^ \t]+[ \t]+(.+)$"
    )).unwrap()
    });
    static WINDOWS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:([a-zA-Z-]{5,7})[ \t]+)?[0-9./-]+[ \t]+[0-9:]+(?:[ \t]*[AP]M)?",
            r"[ \t]+(?:(<DIR>|[0-9,]+)[ \t]+)?(.+)$"
        ))
        .unwrap()
    });
    if let Some(cap) = LONG.captures(row) {
        return (cap.get(2).unwrap().as_str(), &cap[1] == "d");
    }
    if let Some(cap) = WINDOWS.captures(row) {
        return (
            cap.get(3).unwrap().as_str(),
            cap.get(1).is_some_and(|m| m.as_str().starts_with('d'))
                || cap.get(2).is_some_and(|m| m.as_str() == "<DIR>"),
        );
    }
    (row, row.ends_with(['/', '\\']))
}

fn noise(path: &str) -> Option<&str> {
    let mut end = 0;
    for part in path.split_inclusive('/') {
        end += part.len();
        if matches!(
            part,
            "node_modules/"
                | ".git/"
                | "target/"
                | "dist/"
                | "build/"
                | "__pycache__/"
                | ".next/"
                | "vendor/"
        ) {
            return Some(&path[..end]);
        }
    }
    None
}

pub(super) fn list(text: &str, c: &CompactConfig) -> Output {
    with_statistics(text, |records| entries(records, c))
}

fn entries(text: &str, c: &CompactConfig) -> Output {
    let mut out = Output::default();
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    let mut counts = BTreeMap::<String, usize>::new();
    let mut entries = 0;
    let mut more = 0;
    let mut parents = Vec::<&str>::new();
    let mut directory = "";
    for row in text.lines() {
        let line = row.trim();
        if is_proof_or_critical(row) {
            out.push(row);
            continue;
        }
        if let Some(dir) = line
            .strip_prefix("Directory: ")
            .or_else(|| line.strip_prefix("Directory of "))
        {
            directory = dir.trim();
            out.omitted += 1;
            continue;
        }
        if line.is_empty()
            || ["total ", "Volume ", "Mode ", "---- ", "PSParentPath"]
                .iter()
                .any(|p| line.starts_with(p))
            || line.contains("File(s)")
            || line.contains("Dir(s)")
        {
            out.omitted += 1;
            continue;
        }
        let (name, is_dir) = entry(line);
        if matches!(name, "." | "..") {
            out.omitted += 1;
            continue;
        }
        let mut path = if let Some((prefix, leaf)) = row.trim_end().split_once("── ") {
            let depth = prefix.chars().count() / 4;
            parents.truncate(depth);
            parents.push(leaf);
            parents.join("/")
        } else if !directory.is_empty() {
            format!("{directory}/{name}")
        } else {
            name.to_owned()
        };
        path = path.replace('\\', "/");
        if is_dir && !path.ends_with('/') {
            path.push('/');
        }
        if let Some(dir) = noise(&path) {
            *counts.entry(dir.to_owned()).or_default() += 1;
            out.omitted += 1;
            continue;
        }
        if entries >= c.max_fs_entries {
            more += 1;
            out.omitted += 1;
            continue;
        }
        entries += 1;
        let (parent, base) = path
            .trim_end_matches('/')
            .rsplit_once('/')
            .unwrap_or(("", path.trim_end_matches('/')));
        let label = if parent.is_empty() && path.starts_with('/') {
            "/".to_owned()
        } else if parent.is_empty() {
            if is_dir {
                "dirs".to_owned()
            } else {
                "files".to_owned()
            }
        } else {
            format!("{parent}/")
        };
        groups
            .entry(label)
            .or_default()
            .push(format!("{}{}", base, if is_dir { "/" } else { "" }));
    }
    for (dir, names) in groups {
        out.push(format!("{dir}: {}", names.join(", ")));
    }
    for (dir, count) in counts {
        out.push(format!("{dir} ({count} entries)"));
    }
    if more > 0 {
        out.push(format!("(+{more} more entries)"));
    }
    out
}

pub(super) fn read(text: &str, c: &CompactConfig) -> Output {
    let mut out = Output::default();
    let n = text.lines().count();
    let limit = c.max_generic_lines;
    let middle = limit..n.saturating_sub(limit);
    let mut blank = false;
    let mut start = None;
    for (i, row) in text.lines().enumerate() {
        if middle.contains(&i) && !is_proof_or_critical(row) {
            start.get_or_insert(i + 1);
            out.omitted += 1;
            continue;
        }
        if let Some(first) = start.take() {
            out.push(format!("[... lines {first}-{i} omitted ...]"));
            blank = false;
        }
        if blank && row.trim().is_empty() {
            out.omitted += 1;
            continue;
        }
        blank = row.trim().is_empty();
        out.line(row, c.max_line_chars);
    }
    if let Some(first) = start {
        out.push(format!("[... lines {first}-{n} omitted ...]"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Family, compress, fixture};
    use super::*;

    #[test]
    fn previews_and_statistics_survive_exhausted_match_and_list_budgets() {
        let path = "src/long enough path/file.rs";
        let stats = "\n9 matches\n9 matched lines\n2 files searched\n";
        let mut raw = (1..=7)
            .map(|n| format!("{path}:{n}:07:hit\n"))
            .collect::<String>();
        let markers = format!(
            "{path}:8:07:preview [... 3 more matches]\n{path}:9:03:preview [Omitted end of long line]\n"
        );
        raw.push_str(&markers);
        raw.push_str(stats);
        let display = compress(Family::Rg, None, &raw, None, &Default::default());
        assert_eq!(display.omitted_lines, 1);
        assert!(
            display
                .display
                .ends_with(&format!("  ... (+1 more in file)\n{markers}{stats}"))
        );

        let files = format!("{path}\nsrc/long enough path/second.rs\n{stats}");
        let display = compress(
            Family::Rg,
            Some("rg --files --stats"),
            &files,
            None,
            &Default::default(),
        );
        assert_eq!(
            display.display,
            format!("src/long enough path/: file.rs, second.rs\n{stats}")
        );
    }

    #[test]
    fn two_hundred_hits_group_by_path_and_budget_both_axes() {
        let mut raw = String::new();
        for i in 0..200 {
            raw.push_str(&format!("src/components/navigation/routes/module_{:02}.ts:{}:    export const heading = 'Results';\n",i/10,i%10+1));
        }
        raw.push_str("src/last.rs:300: SKIP unavailable database\nsrc/last.rs:301: EXECUTED slow case\nrg: error: unreadable input\n");
        for cmd in [
            "rg -n Results",
            "git grep -n Results",
            "grep -rn Results",
            "Select-String Results",
        ] {
            let display = fixture(
                Family::Rg,
                cmd,
                &raw,
                2,
                70,
                &[
                    "module_00.ts\nL1: export",
                    "(+4 more in file)",
                    "[+154 matches across 15 more files omitted]",
                    "SKIP unavailable database",
                    "EXECUTED slow case",
                    "rg: error: unreadable input",
                ],
            );
            assert_eq!(display.lines().filter(|s| s.starts_with('L')).count(), 30);
        }
        let raw = format!(
            "C:\\src\\app.js:43:{}\nC:\\src\\app.js:44: value\nC:\\src\\app.js:44: value\n",
            "界".repeat(2200)
        );
        let outcome = compress(Family::Rg, None, &raw, None, &Default::default());
        assert!(outcome.display.starts_with("C:\\src\\app.js\nL43: 界"));
        assert!(outcome.display.ends_with("...\nL44: value\n"));
        assert_eq!(outcome.omitted_lines, 1);
        assert!(outcome.truncated);

        let separated = raw.replacen('\n', "\n--\n", 1);
        let outcome = compress(Family::Rg, None, &separated, None, &Default::default());
        assert_eq!(outcome.display, separated);
        assert_eq!(outcome.omitted_lines, 0);
        assert!(!outcome.truncated);
    }

    #[test]
    fn selected_context_keeps_all_locations_and_bodies_without_a_command_hint() {
        let mut raw = String::from("101:07:func (s *Service) lockMaintenanceRenewal(ctx) {\r\n");
        for number in 102..139 {
            raw.push_str(&format!(
                "{number}-        call(\"中文:42:值-13-\", {number})\r\n"
            ));
        }
        raw.push_str("--\r\n190-\r\n191:02:next");
        for start in ["101:", "107-"] {
            let input = &raw[raw.find(start).unwrap()..];
            let result = compress(Family::Rg, None, input, None, &Default::default());
            assert!(result.applied && !result.truncated);
            assert_eq!(result.omitted_lines, 0);
            assert_eq!(result.display.lines().count(), input.lines().count());
            assert_eq!(
                result.display,
                input
                    .replace("\r\n", "\n")
                    .replace("-        call", "-  call")
            );
        }
        let raw = "7:if ready:\n8-  if locked:\n9-    release()\n10-  finish()\n";
        let result = compress(Family::Rg, None, raw, None, &Default::default());
        assert_eq!(
            result.display,
            "7:if ready:\n8- if locked:\n9-  release()\n10- finish()\n"
        );
    }

    #[test]
    fn context_paths_reset_at_group_and_diagnostic_boundaries_in_input_order() {
        let a = r"C:\work tree\模块-2026-12\handler.go";
        let b = "src/目录/另一份.go";
        let evidence = format!("{a}-5-{}最后证据:14:保留", "长".repeat(200));
        let raw = format!(
            "{a}-1-first\n{a}-2-before\n{a}:003:07:hit\n{a}-4-value\n{evidence}\n--\n\
             {a}-6-next\n{a}:7:second\n{b}:8:third\n{b}-9-after\n\
             rg: error: 拒绝访问\n{b}:10:fourth\n{a}:11:back\n{a}-12-SKIP database\n"
        );
        let expected = format!(
            "[rg :N: -N- = same path]\n{a}-1-first\n-2-before\n{a}:003:07:hit\n-4-value\n{evidence}\n--\n\
             {a}-6-next\n{a}:7:second\n{b}:8:third\n-9-after\n\
             rg: error: 拒绝访问\n{b}:10:fourth\n{a}:11:back\n{a}-12-SKIP database\n"
        );
        for hint in [None, Some("rg -n -C2 hit .")] {
            let result = compress(Family::Rg, hint, &raw, None, &Default::default());
            assert_eq!(result.display, expected);
            assert_eq!(result.omitted_lines, 0);
            assert!(!result.truncated);
        }
    }

    #[test]
    fn selected_context_without_a_hit_never_invents_a_match() {
        let path = "src/very long directory/模块-2026-12.rs";
        let raw = (11..22)
            .map(|n| format!("{path}-{n}-context {n}\n"))
            .collect::<String>();
        let result = compress(Family::Rg, None, &raw, None, &Default::default());
        assert!(result.applied && !result.truncated);
        let (_, display) = result.display.split_once('\n').unwrap();
        assert_eq!(display.replace("\n-", &format!("\n{path}-")), raw);
        for input in [
            "rg: error: 文件:22: 不存在\nrg: error: 文件:22: 不存在\n",
            "unrecognized: only text\nsource - something\n"
                .repeat(10)
                .as_str(),
            "102-log.rs:3: message\n103-log.rs:4: message\n",
        ] {
            let result = compress(Family::Rg, None, input, None, &Default::default());
            assert_eq!(result.display, input);
            assert!(!result.applied);
        }
    }

    #[test]
    fn numbered_paths_and_interleaved_proof_keep_their_position_and_budget() {
        let path = "src/模块-2026-12/maintenance.go";
        let mut raw = (1..=9)
            .map(|n| format!("{path}:{n}:07:value {n}\n"))
            .collect::<String>();
        raw.push_str(&format!(
            "{path}:10:exit code 43\nsrc/other.go:1:other\n{path}:11:test result: ok.\n"
        ));
        let result = compress(Family::Rg, None, &raw, None, &Default::default());
        assert!(
            result
                .display
                .contains("L6: 07:value 6\n  ... (+3 more in file)")
        );
        assert!(result.display.ends_with(&format!(
            "{path}:10:exit code 43\nsrc/other.go\nL1: other\n{path}:11:test result: ok.\n"
        )));
        assert_eq!(result.omitted_lines, 3);
    }

    #[test]
    fn source_line_numbers_and_error_identifiers_share_the_normal_budget() {
        let mut input = (500..600)
            .map(|n| format!("src/error.rs:{n}:    assert_eq!(error.kind(), expected);\n"))
            .collect::<String>();
        input.push_str(
            "src/error.rs:601:7:error: missing column\nsrc/error.rs:602:SKIP unavailable\n",
        );
        let result = compress(
            Family::Rg,
            Some("rg -n error"),
            &input,
            Some(0),
            &Default::default(),
        );
        assert!(result.display.contains("(+94 more in file)"));
        assert!(result.display.contains("601:7:error: missing column"));
        assert!(result.display.contains("602:SKIP unavailable"));
    }

    #[test]
    fn ls_find_fd_and_powershell_preserve_names_and_noise_counts() {
        let mut raw =
            "total 12344\ndrwxr-xr-x  5 developer staff     160 Dec  1 12:00 src\n".to_owned();
        let mut find = String::new();
        let mut ps = String::from(
            "    Directory: C:\\work\nMode   LastWriteTime Length Name\n----   ------------- ------ ----\nd----    12/13/2026   4:23 PM      src\n",
        );
        for i in 0..240 {
            raw.push_str(&format!(
                "-rw-r--r--  1 developer staff    1345 Dec  4 12:31 module {i}.rs\n"
            ));
            ps.push_str(&format!(
                "-a---    12/13/2026   4:23 PM   1424 module {i}.rs\n"
            ));
            find.push_str(&format!(
                "./node_modules/library/{i}/package.json\n./src/pages/view{i}.tsx\n"
            ));
        }
        fixture(
            Family::Generic,
            "ls -la",
            &raw,
            0,
            70,
            &["dirs: src/", "files: module 0.rs", "(+209 more entries)"],
        );
        fixture(
            Family::Generic,
            "Get-ChildItem",
            &ps,
            0,
            70,
            &["C:/work/", "src/", "module 1.rs", "(+209 more entries)"],
        );
        for cmd in ["find .", "fd"] {
            fixture(
                Family::Generic,
                cmd,
                &find,
                0,
                70,
                &[
                    "./node_modules/ (240 entries)",
                    "./src/pages/: view0.tsx",
                    "(+208 more entries)",
                ],
            );
        }
        assert_eq!(
            entry("12/13/2026  04:23 PM    <DIR>          My Documents"),
            ("My Documents", true)
        );
        let listing = ".\n├── src\n│   ├── main.rs\n│   └── lib.rs\n└── vendor\n    └── index.js\n";
        let tree = list(listing, &Default::default()).lines.join("\n");
        assert!(tree.contains("src/: main.rs, lib.rs") && tree.contains("vendor/ (1 entries)"));
    }

    #[test]
    fn read_keeps_source_line_ranges_and_embedded_evidence() {
        let mut raw = "line one\n\n\n\n".to_owned();
        for i in 5..=400 {
            if i == 201 {
                raw.push_str("EXECUTED smoke\n");
            } else {
                raw.push_str(&format!("let view_{i} = load_view({i});\n"));
            }
        }
        let display = fixture(
            Family::Generic,
            "Get-Content lib.rs",
            &raw,
            0,
            65,
            &[
                "line one\n\nlet view_5",
                "lines 33-200 omitted",
                "EXECUTED smoke",
                "lines 202-368 omitted",
                "let view_400",
            ],
        );
        assert!(!display.contains("\n\n\n"));
    }
}

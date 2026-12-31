fn shrinks(input: &str, output: &str) {
    assert!(output.chars().count() < input.chars().count(), "{output}");
    assert!(output.len() < input.len(), "{output}");
}

fn ordered(output: &str, evidence: &[&str]) {
    let mut remaining = output;
    for detail in evidence {
        let position = remaining
            .find(detail)
            .unwrap_or_else(|| panic!("missing or reordered {detail:?}:\n{output}"));
        remaining = &remaining[position + detail.len()..];
    }
}

fn rg_context(path: &str, first: usize) -> String {
    let mut input = String::new();
    for group in 0..8 {
        let line = first + group * 10;
        input.push_str(&format!(
            "{path}-{line}-before {group} 界\n{path}:{}:17:hit {group} 🦀\n{path}-{}-after {group}\n",
            line + 1,
            line + 2
        ));
        if group != 7 {
            input.push_str("--\n");
        }
    }
    input
}

fn rg_evidence(output: &str, path: &str, first: usize) {
    let path_at = output
        .find(path)
        .unwrap_or_else(|| panic!("missing {path}: {output}"));
    let mut details = Vec::new();
    for group in 0..8 {
        let line = first + group * 10;
        details.push(format!("-{line}-before {group} 界"));
        details.push(format!(":{}:17:hit {group} 🦀", line + 1));
        details.push(format!("-{}-after {group}", line + 2));
        if group != 7 {
            details.push("--\n".to_owned());
        }
    }
    ordered(
        &output[path_at..],
        &details.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

fn check_rg_context(path: &str) {
    let input = rg_context(path, 100);
    let output = super::display("balanced", "rg", &input);
    rg_evidence(&output, path, 100);
    assert_eq!(output.lines().filter(|line| *line == "--").count(), 7);
    shrinks(&input, &output);
}

#[test]
fn rg_context_windows_unicode_path_shrinks_with_every_location() {
    check_rg_context(r"C:\synthetic workspace\long repeated directory\模块 12-34.rs");
}

#[test]
fn rg_context_numeric_dash_filename_shrinks_with_every_location() {
    check_rg_context("synthetic long directory/nested component/123-45-file.rs");
}

#[test]
fn rg_context_unicode_space_filename_shrinks_with_every_location() {
    check_rg_context("synthetic long directory/nested component/文件 with spaces.rs");
}

#[test]
fn rg_multiple_files_reestablish_path_after_separators_and_diagnostics() {
    let first = "synthetic repeated directory/first module.rs";
    let second = "synthetic repeated directory/第二 module.rs";
    let diagnostic = "rg: unreadable fixture: 权限不足 (os error 13)\n";
    let input = format!(
        "{}--\n{diagnostic}{}--\n{}",
        rg_context(first, 100),
        rg_context(second, 300),
        rg_context(first, 500)
    );
    let output = super::display("balanced", "rg", &input);
    let mut remaining = output.as_str();
    for (path, start, next) in [(first, 100, diagnostic), (second, 300, "-500-before 0 界")] {
        let end = remaining.find(next).unwrap();
        rg_evidence(&remaining[..end], path, start);
        remaining = &remaining[end..];
    }
    ordered(
        &output,
        &[
            diagnostic,
            second,
            ":371:17:hit 7 🦀",
            first,
            ":501:17:hit 0 🦀",
            "-572-after 7",
        ],
    );
    assert_eq!(output.lines().filter(|line| *line == "--").count(), 23);
    shrinks(&input, &output);
}

#[test]
fn rg_bare_and_ambiguous_records_are_not_assigned_an_invented_path() {
    for input in [
        "12-before\n13:17:hit\n14-after\n--\n15:4:next\n",
        "123-45-context\n123:17:hit\n123-46-more\n",
        "file:12:payload:34:ambiguous\nfile-13-context:22:ambiguous\n",
        "x:1:a\nx:2:b\n",
    ] {
        assert_eq!(super::display("balanced", "rg", input), input);
    }
    let path = "synthetic repeated directory/unambiguous file.rs";
    let ambiguous = "--\n12-bare before\n13:17:bare hit\n14-bare after\n";
    let input = format!("{}{ambiguous}", rg_context(path, 100));
    let output = super::display("balanced", "rg", &input);
    assert!(output.ends_with(ambiguous), "{output}");
}

#[test]
fn git_short_status_retains_xy_branch_conflicts_and_rename_identity() {
    let prefix = "synthetic-directory/long-shared-component/another-component/";
    let branch = "## feature...origin/feature [ahead 2, behind 3]\n";
    let mut input = branch.to_owned();
    let mut rows = Vec::new();
    for (index, status) in ["M ", " M", "MM", "A ", " D", "??", "UU", "AA"]
        .iter()
        .cycle()
        .take(32)
        .enumerate()
    {
        let filename = format!("module-{index:02}.rs");
        input.push_str(&format!("{status} {prefix}{filename}\n"));
        rows.push((*status, filename));
    }
    let rename = "R  \"old name.rs\" -> \"new name.rs\"\n";
    let quoted = "?? \"escaped\\tname.rs\"\n";
    input.push_str(rename);
    input.push_str(quoted);
    let output = super::display("balanced", "git-status", &input);
    ordered(
        &output,
        &[
            branch,
            prefix,
            "module-00.rs",
            "module-31.rs",
            rename,
            quoted,
        ],
    );
    ordered(
        &output,
        &rows
            .iter()
            .map(|(_, filename)| filename.as_str())
            .collect::<Vec<_>>(),
    );
    for (status, filename) in rows {
        let line = output
            .lines()
            .find(|line| line.ends_with(&filename))
            .unwrap();
        assert!(
            line.contains(&format!("{status} {filename}"))
                || line.contains(&format!("{status} {prefix}{filename}")),
            "lost XY {status:?}: {line}"
        );
    }
    shrinks(&input, &output);
}

#[test]
fn git_diff_keeps_hunks_changes_metadata_and_repeated_diagnostics() {
    let input = format!(
        "diff --git a/module.rs b/module.rs\nindex 1111111..2222222 100644\n--- a/module.rs\n+++ b/module.rs\n@@ -1,43 +1,43 @@ fn first()\n{}-old value\n+new 值\n warning: repeated evidence\n warning: repeated evidence\n@@ -80,2 +80,2 @@ fn second()\n-previous\n+replacement\n unchanged\n",
        " unchanged ordinary context\n".repeat(40)
    );
    let output = super::display("balanced", "git-diff", &input);
    ordered(
        &output,
        &[
            "module.rs",
            "@@ -1,43 +1,43 @@ fn first()",
            "-old value",
            "+new 值",
            " warning: repeated evidence",
            " warning: repeated evidence",
            "@@ -80,2 +80,2 @@ fn second()",
            "-previous",
            "+replacement",
        ],
    );
    assert!(output.contains("not a patch"), "{output}");
    shrinks(&input, &output);
}

#[test]
fn git_diff_keeps_binary_rename_mode_and_error_metadata() {
    let input = "diff --git a/old.bin b/new.bin\nsimilarity index 100%\nrename from old.bin\nrename to new.bin\ndiff --git a/image.bin b/image.bin\nold mode 100644\nnew mode 100755\nindex 3333333..4444444\nBinary files a/image.bin and b/image.bin differ\nerror: synthetic patch diagnostic\n";
    let output = super::display("balanced", "git-diff", input);
    ordered(&output, &input.lines().collect::<Vec<_>>());
}

#[test]
fn git_diffstat_preserves_file_identity_counts_and_binary_markers() {
    let prefix = "synthetic directory/long shared component/another component/";
    let mut input = String::new();
    let mut details = vec![prefix.to_owned()];
    for index in 0..24 {
        let filename = format!("module-{index:02}.rs");
        input.push_str(&format!(" {prefix}{filename} | 12 +++++++-----\n"));
        details.push(filename);
    }
    let binary = " image.bin | Bin 80 -> 120 bytes\n";
    let total = " 25 files changed, 168 insertions(+), 120 deletions(-)\n";
    input.push_str(binary);
    input.push_str(total);
    input.push_str("warning: synthetic diffstat diagnostic\n");
    details.extend([
        binary.to_owned(),
        total.to_owned(),
        "warning: synthetic diffstat diagnostic".to_owned(),
    ]);
    let output = super::display("balanced", "git-diff", &input);
    ordered(
        &output,
        &details.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    for index in 0..24 {
        let filename = format!("module-{index:02}.rs");
        let line = output
            .lines()
            .find(|line| line.contains(&filename))
            .unwrap();
        let mut fields = line.rsplit_once('|').unwrap().1.split_whitespace();
        assert_eq!(fields.next(), Some("12"));
        let mut positive = 0;
        let mut negative = 0;
        for bar in fields {
            if bar.chars().all(|symbol| matches!(symbol, '+' | '-')) {
                positive += bar.matches('+').count();
                negative += bar.matches('-').count();
            } else if let Some(count) = bar.strip_prefix("+*") {
                positive += count.parse::<usize>().unwrap();
            } else if let Some(count) = bar.strip_prefix("-*") {
                negative += count.parse::<usize>().unwrap();
            } else {
                panic!("unreadable diffstat bar: {line}");
            }
        }
        assert_eq!((positive, negative), (7, 5), "{line}");
    }
    shrinks(&input, &output);
}

#[test]
fn git_log_preserves_commit_order_authorship_and_multiline_evidence() {
    let mut input = String::new();
    let mut details = Vec::new();
    for index in 1..=12 {
        let identity = format!("{index:040x}");
        let subject = format!("revision {index}: 模块 change");
        input.push_str(&format!("commit {identity}\nAuthor: Synthetic Person <fixture@example.invalid>\nDate:   Thu Jan 1 00:00:00 2026 +0000\n\n    {subject}\n\n    EXECUTED local fixture {index}\n    SKIP unavailable target {index}\n\n"));
        details.push(identity);
        details.push(subject);
        details.push(format!("EXECUTED local fixture {index}"));
        details.push(format!("SKIP unavailable target {index}"));
    }
    let output = super::display("balanced", "git-log", &input);
    ordered(
        &output,
        &details.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    assert!(output.contains("Synthetic Person <fixture@example.invalid>"));
    assert!(output.contains("Thu Jan 1 00:00:00 2026 +0000"));
    shrinks(&input, &output);
}

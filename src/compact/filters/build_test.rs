use super::{CompactConfig, Family, Output, is_proof_or_critical, proof};
use regex::Regex;
use std::sync::LazyLock;

fn passed(line: &str) -> bool {
    static PASS: LazyLock<regex::RegexSet> = LazyLock::new(|| {
        regex::RegexSet::new([
            r"^Test Case '.+' passed \([0-9.]+ seconds\)\.?$",
            r"^.+ \.{3} ok \([0-9.]+(?:ms|s)\)$",
            r"^\.+ +[0-9]+ / [0-9]+ \( *[0-9]+%\)$",
            r"^test .+ \.\.\. ok$",
            r"^test.+ \(.+\) \.\.\. ok$",
            r"^(?:ok [0-9]+ - |\(pass\) |PASS[ \t]+|Passed |[✓✔√·] |--- PASS: )",
            r"^.+::.+ PASSED(?: +\[ *[0-9]+%\])?$",
            r"^(?:[^ ]+\.py +)?\.+(?: +\[ *[0-9]+%\])?$",
            r"^[0-9]+/[0-9]+ Test +#[0-9]+: .+ \.{2,} +Passed ",
        ])
        .unwrap()
    });
    PASS.is_match(line)
}

fn routine(line: &str) -> bool {
    static PROGRESS: LazyLock<regex::RegexSet> = LazyLock::new(|| {
        regex::RegexSet::new([
            // Cargo, Go and Playwright. A start is never a passing test.
            r"^(?:Compiling|Checking|Downloading|Downloaded|Fresh|Blocking|Finished|Doc-tests) ",
            r"^Running (?:unittests|tests/)|^running [0-9]+ tests?$|^= note: ",
            r"^=== (?:RUN|PAUSE|CONT) |^\[?[0-9]+/[0-9]+\]? .*? › ",
            // Package managers and JS build progress. Anchor the version to
            // avoid consuming diffs such as '+ Received: 403'.
            r"^npm (?:http|timing|sill|verbose|info) ",
            r"^(?:Progress:|Resolved|Resolving|Fetching|Linking|Building fresh|Packages:) ",
            r"^[+−] [a-zA-Z0-9_@./-]+ v?[0-9]+\.[0-9]+\.[0-9]+$",
            r"^[0-9]+ packages? (?:is|are) looking for funding|^run .npm fund|^found 0 vulnerabilities",
            r"^\[[0-9]+/[0-9]+\] (?:Resolving|Fetching|Linking|Building)|^(?:➤ )?YN0000:",
            r"^(?:transforming|rendering chunks|computing gzip size)|^(?:dist|build)/.+ kB",
            r"^.+\.(?:js|tsx?|jsx|json|css|md|html|vue) [0-9]+ms \(unchanged\)$",
            // Python collection and installation.
            r"^=+ test session starts|^platform .+ -- Python |^(?:rootdir:|configfile:|plugins:|cachedir:|collecting) ",
            r"^collected [0-9]+ items?",
            r"^(?:Collecting|Using cached|Installing collected packages:|Requirement already satisfied:|Preparing metadata|Successfully built|Prepared|Audited|Building wheel for) ",
            r"^[=→━ ]+ [0-9.]+/[0-9.]+ [kM]B ",
            // Gradle, CMake, Ninja, Maven, MSBuild, make.
            r"^> Task :.+ (?:UP-TO-DATE|FROM-CACHE|NO-SOURCE)$",
            r"^\[ *(?:[0-9]+%|[0-9]+/[0-9]+)\] (?:Building|Linking|Built) ",
            r"^\[INFO\] (?:Downloading|Downloaded|Compiling|Running|---) ",
            r"^\[info\] (?:compiling |done compiling|loading project |loading settings |set current project )",
            r"^\[[0-9]+/[0-9]+\] (?:Compiling |Linking |Emitting module |Write sources)",
            r"^Determining projects to restore|^Restored ",
            r"^(?:gcc|g\+\+|cc|clang\+\+) .+ -c ",
            r"^[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] ",
        ]).unwrap()
    });
    PROGRESS.is_match(line)
}

fn stack_frame(line: &str) -> bool {
    line.starts_with("at ")
        || line.starts_with("File \"")
        || line.starts_with("❯ ") && !line.contains(" > ") && line.contains(':')
}

fn rust_span(line: &str) -> bool {
    line.starts_with("--> ")
        || line.starts_with('|')
        || line.starts_with("::: ")
        || line
            .split_once('|')
            .is_some_and(|(n, _)| n.trim().parse::<usize>().is_ok())
}

// Only match the two standard omission footers. A nested command failure or
// a diagnostic mentioning a recovery command must remain visible.
fn recovery_notice(line: &str) -> bool {
    static NOTICE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^\[keel: (?:[1-9][0-9]* lines omitted|output truncated)",
            r" \| full: keel output show [0-9a-f]{8}\]$",
        ))
        .unwrap()
    });
    line.starts_with("[keel: ") && NOTICE.is_match(line)
}

// Exit reports may be prefixed with normal progress markers (npm verbose,
// CI job names) or indented like rustfmt context.
pub(super) fn termination(row: &str) -> bool {
    static STATUS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i-u)\b(?:exit(?:ed)?[ _-](?:code|status)|npm (?:verbose|info) (?:exit|code)",
            r"|terminated|killed|sig(?:kill|term|abrt|segv)|process completed)\b"
        ))
        .unwrap()
    });
    STATUS.is_match(row)
}

// rustfmt emits plain "Diff in <file>:<line>:" headers, including drive
// letters on Windows. Only suppress unchanged context inside these hunks.
// In particular, don't feed lines from the source through test/log rules.
fn rustfmt_diff(text: &str) -> Option<Output> {
    fn header(row: &str) -> bool {
        row.strip_prefix("Diff in ")
            .and_then(|s| s.strip_suffix(':'))
            .and_then(|s| s.rsplit_once(':'))
            .is_some_and(|(file, n)| !file.is_empty() && n.parse::<usize>().is_ok_and(|n| n > 0))
    }
    if !text.lines().any(header) {
        return None;
    }
    let mut out = Output::default();
    let mut hunk = false;
    let (mut hunks, mut added, mut removed) = (0, 0, 0);
    for row in text.lines() {
        if header(row) {
            hunk = true;
            hunks += 1;
        } else if hunk && row.starts_with('+') {
            added += 1;
        } else if hunk && row.starts_with('-') {
            removed += 1;
        } else if hunk
            && row.starts_with(' ')
            && !termination(row)
            && !super::powershell::diagnostic(row)
        {
            if !is_proof_or_critical(row) {
                out.omitted += 1;
                continue;
            }
        } else {
            hunk = false;
        }
        out.push(row);
    }
    if added + removed == 0 || out.omitted == 0 {
        return Some(Output::default());
    }
    out.lines
        .insert(0, format!("rustfmt: {hunks} hunks (+{added} -{removed})"));
    Some(out)
}

pub(super) fn build(family: Family, text: &str, code: Option<i32>, c: &CompactConfig) -> Output {
    if family == Family::Developer
        && let Some(diff) = rustfmt_diff(text)
    {
        return diff;
    }
    static INSTALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:added |installed |Installed )?([0-9]+) packages?(?:, and audited [0-9]+ packages?)? in ([0-9.]+[a-z]+)"
    ).unwrap()
    });
    let mut out = Output::default();
    let mut frames = 0;
    let mut pass_rows = 0;
    let mut finished = None;
    let cargo_success = family == Family::CargoTest && code == Some(0);
    let mut nested_notices = Vec::new();
    let mut rows = text.lines().peekable();
    let mut summaries = Vec::new();
    while let Some(row) = rows.next() {
        let line = row.trim();
        if cargo_success && recovery_notice(line) {
            nested_notices.push(row);
        } else if proof(line) || termination(line) || code.is_none() && is_proof_or_critical(line) {
            out.push(row);
        } else if line.starts_with("# Subtest: ")
            && rows
                .peek()
                .is_some_and(|next| next.trim_start().starts_with("ok "))
        {
            out.omitted += 1;
        } else if stack_frame(line) {
            if line.contains("node_modules/")
                || line.contains("node_modules\\")
                || line.contains("site-packages/")
                || line.contains("site-packages\\")
                || line.contains("node:internal")
                || frames >= 5
            {
                out.omitted += 1;
            } else {
                out.push(row);
                frames += 1;
            }
        } else if line.starts_with("test result: ok.") && code == Some(0) {
            summaries.push(line);
        } else if line.starts_with("error[")
            || line.starts_with("error: ")
            || line.starts_with("warning: ")
        {
            let mut block = row.to_owned();
            while let Some(&next) = rows.peek() {
                if proof(next) || !rust_span(next.trim()) {
                    break;
                }
                block.push('\n');
                block.push_str(next);
                rows.next();
            }
            out.push(block);
            frames = 0;
        } else if line.starts_with("For more information about this error, try rustc --explain") {
            out.omitted += 1;
        } else if family == Family::CargoTest
            && line.starts_with("test ")
            && line.ends_with(" ... ok")
            && !line[5..]
                .trim_end_matches(" ... ok")
                .contains(char::is_whitespace)
        {
            pass_rows += 1;
            out.omitted += 1;
        } else if is_proof_or_critical(line) {
            out.push(row);
            frames = 0;
        } else if passed(line) && !(line == "..." && row.starts_with(char::is_whitespace)) {
            pass_rows += 1;
            out.omitted += 1;
            // Node emits a YAML timing block after each passing TAP record.
            // Only consume known metadata. Failure blocks contain the actual
            // assertion, expected/actual fields, stack and test name.
            if line.starts_with("ok ") && rows.peek().is_some_and(|s| s.trim() == "---") {
                rows.next();
                out.omitted += 1;
                while let Some(&meta) = rows.peek() {
                    let field = meta.trim();
                    if field == "..." {
                        rows.next();
                        out.omitted += 1;
                        break;
                    }
                    if !(field.starts_with("duration_ms: ")
                        || field == "type: 'test'"
                        || field == "type: 'suite'")
                        || is_proof_or_critical(field)
                    {
                        break;
                    }
                    rows.next();
                    out.omitted += 1;
                }
            }
        } else if line.is_empty()
            || routine(line)
            || cargo_success && line.starts_with(r"Running tests\")
        {
            if line.starts_with("Finished ") {
                finished = Some(line);
            }
            out.omitted += 1;
        } else if code == Some(0)
            && let Some(m) = INSTALL.captures(line)
        {
            out.push(format!("ok: installed {} packages in {}", &m[1], &m[2]));
        } else {
            // Unknown lines may be assertion diffs, expected/actual values,
            // failing case names or output from a compiler we haven't seen.
            if code != Some(0) {
                out.push(row);
            } else {
                out.line(row, c.max_line_chars);
            }
        }
    }
    if let [notice] = nested_notices.as_slice() {
        out.push(*notice);
    } else if !nested_notices.is_empty() {
        let truncated = nested_notices
            .iter()
            .filter(|row| row.contains("output truncated"))
            .count();
        let mut message = format!("Nested Keel outputs: {}", nested_notices.len());
        if truncated > 0 {
            message.push_str(&format!(" ({truncated} truncated)"));
        }
        out.omitted += nested_notices.len();
        out.push(message);
    }
    if !summaries.is_empty() {
        summarize(&mut out, &summaries, cargo_success);
    } else if code == Some(0) && out.lines.is_empty() {
        if pass_rows > 0 {
            // A row may describe an entire suite or a dot progress bar.
            out.push(format!("ok: {pass_rows} passing rows"));
        } else if let Some(line) = finished {
            out.push(line);
            out.omitted -= 1;
        } else {
            out.push("ok");
        }
    }
    if family == Family::CargoTest
        && out.lines.is_empty()
        && code.is_some_and(|v| v != 0)
        && out.omitted > 1
    {
        out.push(format!("[{} routine lines omitted]", out.omitted));
    }
    // A final display pipeline has no producer status. Repeated diagnostics
    // can refer to distinct locations, including the actual terminating error.
    if code.is_some() {
        out.cluster();
    }
    out
}

fn summarize(out: &mut Output, summaries: &[&str], cargo_success: bool) {
    static TOTALS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"^test result: ok\. ([0-9]+) passed; ([0-9]+) failed; ([0-9]+) ignored; ([0-9]+) measured; ",
        r"([0-9]+) filtered out(?:; finished in ([0-9.]+)s)?$"
    )).unwrap()
    });
    if summaries.len() > 2 || cargo_success {
        let mut counts = [0u64; 5];
        let mut elapsed = 0f64;
        let totals = summaries.iter().try_for_each(|line| {
            let cap = TOTALS.captures(line)?;
            for (i, n) in counts.iter_mut().enumerate() {
                *n = n.checked_add(cap[i + 1].parse().ok()?)?;
            }
            elapsed += cap
                .get(6)
                .map_or(Some(0.), |v| v.as_str().parse::<f64>().ok())?;
            Some(())
        });
        if totals.is_some() && counts[1] == 0 {
            let [passed, failed, ignored, measured, filtered] = counts;
            let suites = summaries.len();
            if cargo_success && measured == 0 && filtered == 0 && ignored == 0 {
                let unit = if suites == 1 { "suite" } else { "suites" };
                out.push(format!("{passed} passed ({suites} {unit}, {elapsed:.2}s)"));
            } else {
                out.push(format!("test result: ok. {passed} passed; {failed} failed; {ignored} ignored; {measured} measured; {filtered} filtered out ({elapsed:.2}s, {suites} suites)"));
            }
            out.omitted += summaries.len() - 1;
            return;
        }
    }
    out.lines.extend(summaries.iter().map(|s| s.to_string()));
}

#[cfg(test)]
mod tests {
    use super::super::{Family, fixture};

    #[test]
    fn rustfmt_keeps_locations_all_edits_and_indented_termination() {
        let context = "     let otherwise_unchanged_value = current();\n".repeat(3);
        let ending = "    Process completed with exit code 37.\n    at fixture.js:12:1\n";
        let input = format!(
            "Diff in C:\\src dir\\demo.rs:87:\n{context}-    let a=1;\n+    let a = 1;\n     assert!(ok);\n{context}{ending}"
        );
        for code in [None, Some(1)] {
            let result = super::super::compress(
                Family::Developer,
                Some("cargo fmt --check"),
                &input,
                code,
                &Default::default(),
            );
            assert_eq!(result.omitted_lines, 6);
            assert!(
                result
                    .display
                    .contains("Diff in C:\\src dir\\demo.rs:87:\n-    let a=1;\n+    let a = 1;\n")
            );
            assert!(result.display.contains("     assert!(ok);\n"));
            assert!(result.display.ends_with(ending));
        }
    }

    #[test]
    fn tap_removes_passing_metadata_but_keeps_assertion_fields() {
        let mut raw = String::from("TAP version 13\n");
        for i in 1..=200 {
            raw.push_str(&format!("# Subtest: parser {i}\nok {i} - parser {i}\n  ---\n  duration_ms: 1.02\n  type: 'test'\n  ...\n"));
        }
        let failure = "# Subtest: rejected token\nnot ok 201 - rejected token\n  ---\n  duration_ms: 0.31\n  error: 'bad token'\n  expected: 401\n  actual: 200\n  ...\n";
        raw.push_str(failure);
        raw.push_str("ok 202 - integration # SKIP no backend\n# EXECUTED parser\n# tests 202\n# pass 200\n# fail 1\n");
        fixture(
            Family::NodeTest,
            "node --test parser.js",
            &raw,
            1,
            85,
            &[
                failure,
                "# SKIP no backend",
                "# EXECUTED parser",
                "# pass 200",
                "# fail 1",
            ],
        );
    }

    #[test]
    fn progress_without_a_result_does_not_invent_a_test_count_or_success() {
        let raw = "=== RUN   TestAuth\n".repeat(70);
        for code in [None, Some(1)] {
            let result = super::super::compress(
                Family::Developer,
                Some("go test"),
                &raw,
                code,
                &Default::default(),
            );
            assert!(!result.applied);
            assert_eq!(result.display, raw);
        }
        let result = super::super::compress(
            Family::Developer,
            Some("go test"),
            &raw,
            Some(0),
            &Default::default(),
        );
        assert!(!result.display.contains("passed"));
        let raw = format!("{raw}--- FAIL: TestAuth (0.3s)\nwrong value\n");
        let result = super::super::compress(
            Family::Developer,
            Some("go test"),
            &raw,
            Some(1),
            &Default::default(),
        );
        assert_eq!(result.display, "--- FAIL: TestAuth (0.3s)\nwrong value\n");
    }

    #[test]
    fn cargo_success_and_failure_are_distinct_and_keep_execution_evidence() {
        let mut raw = String::new();
        for i in 0..320 {
            raw.push_str(&format!("test parser::accepts_valid_record_{i} ... ok\n"));
            if i == 18 {
                raw.push_str("EXECUTED PostgreSQL fixture\n");
            }
            if i == 136 {
                raw.push_str("SKIP external service unavailable\n");
            }
        }
        let total = "test result: ok. 320 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s";
        let display = fixture(
            Family::CargoTest,
            "cargo test",
            &format!("{raw}{total}\n"),
            0,
            85,
            &[
                "320 passed (1 suite, 0.42s)",
                "EXECUTED PostgreSQL fixture",
                "SKIP external service unavailable",
            ],
        );
        assert_eq!(display.lines().count(), 3);
        let failure = "test auth::round_trip ... FAILED\nthread 'auth::round_trip' panicked at src/auth.rs:61:2:\nassertion failed: expected cookie\n  left: 1\n right: 2\nfailures:\n    auth::round_trip\ntest result: FAILED. 320 passed; 1 failed; 0 ignored";
        let failed = fixture(
            Family::CargoTest,
            "cargo test --locked",
            &format!("{raw}{failure}\n"),
            101,
            85,
            &[failure],
        );
        assert!(!failed.contains(" ... ok"));
        let multi = format!("{}\n", total).repeat(24);
        fixture(
            Family::CargoTest,
            "cargo test --workspace",
            &multi,
            0,
            80,
            &["7680 passed", "24 suites"],
        );
    }

    #[test]
    fn cargo_folds_only_recognized_notices_on_success_and_keeps_nonzero_counts() {
        let omitted = "[keel: 4 lines omitted | full: keel output show abcdef01]";
        let clipped = "[keel: output truncated | full: keel output show 01234567]";
        let failed = "[keel: command failed | full: keel output show 98765432]";
        let evidence = "EXECUTED migration\nSKIP replica\nwarning: output truncated by server";
        let summary = "test result: ok. 2 passed; 0 failed; 1 ignored; 3 measured; 4 filtered out; finished in 0.50s";
        let progress = r"Running tests\case.rs (target\debug\deps\case-123.exe)";
        let raw = format!(
            "{progress}\n{omitted}\n{clipped}\n{failed}\n{evidence}\n{summary}\n{summary}\n"
        );
        let success = fixture(
            Family::CargoTest,
            "cargo test",
            &raw,
            0,
            20,
            &[
                "Nested Keel outputs: 2 (1 truncated)",
                "4 passed; 0 failed; 2 ignored; 6 measured; 8 filtered out (1.00s, 2 suites)",
                failed,
                evidence,
            ],
        );
        assert!(!success.contains(omitted) && !success.contains(clipped));
        assert!(!success.contains(progress));
        for (family, command, status) in [
            (Family::CargoTest, "cargo test", Some(101)),
            (Family::CargoTest, "cargo test", None),
            (Family::CargoBuild, "cargo build", Some(0)),
        ] {
            let display =
                super::super::compress(family, Some(command), &raw, status, &Default::default())
                    .display;
            assert!(display.contains(omitted) && display.contains(clipped));
            assert!(display.contains(failed) && display.contains(evidence));
            assert!(display.contains(progress));
        }
    }

    #[test]
    fn rust_spans_and_distinct_compiler_diagnostics_survive_clustering() {
        let mut raw = String::new();
        for i in 1..=60 {
            raw.push_str(&format!("    Checking module{i} v0.4.0\nwarning: unused variable: 'input'\n  --> src/unit{i}.rs:21:7\n   |\n21 |   let input = read();\n   |       ^^^^^\n   = note: generated by macro\n"));
        }
        raw.push_str("error[E0425]: cannot find value 'service' in this scope\n --> src/main.rs:42:8\n42 |    service.run();\n   |    ^^^^^^^\nFor more information about this error, try rustc --explain E0425.\nerror: could not compile app\n");
        let out = fixture(
            Family::CargoBuild,
            "cargo clippy",
            &raw,
            101,
            80,
            &[
                "warning: unused variable: 'input'",
                "--> src/unit1.rs:21:7",
                "src/unit2.rs:21:7",
                "(+58 similar)",
                "error[E0425]: cannot find value 'service'",
                "src/main.rs:42:8",
                "service.run();",
                "error: could not compile app",
            ],
        );
        assert!(!out.contains("= note:") && !out.contains("rustc --explain"));
    }

    #[test]
    fn typescript_and_eslint_do_not_merge_unrelated_messages() {
        let mut tsc = String::new();
        let mut eslint = String::new();
        for i in 1..=240 {
            tsc.push_str(&format!("src/views/card{i}.ts({i},12): error TS2322: Type 'string' is not assignable to type 'number'.\n"));
            eslint.push_str(&format!("  {i}:7   error  'value' is assigned a value but never used  @typescript-eslint/no-unused-vars\n"));
        }
        tsc.push_str(
            "src/root.ts(1,5): error TS2322: incompatible props\nFound 241 errors in 241 files.\n",
        );
        eslint.push_str("✖ 240 problems (240 errors, 0 warnings)\n");
        fixture(
            Family::Developer,
            "npx tsc --noEmit",
            &tsc,
            2,
            80,
            &[
                "card1.ts(1,12)",
                "card2.ts(2,12)",
                "(+238 similar)",
                "error TS2322: incompatible props",
                "Found 241 errors",
            ],
        );
        fixture(
            Family::Generic,
            "eslint src",
            &eslint,
            1,
            80,
            &[
                "@typescript-eslint/no-unused-vars",
                "(+238 similar)",
                "240 problems",
            ],
        );
    }

    #[test]
    fn javascript_stack_frames_and_install_warnings() {
        let mut raw = String::new();
        let mut npm = String::new();
        for i in 0..240 {
            raw.push_str(&format!(" ✓ src/unit/test{i}.test.ts (4 tests) 16ms\n"));
            npm.push_str(&format!(
                "npm http fetch GET 200 https://registry.npmjs.org/lib-{i} 21ms (cache hit)\n"
            ));
        }
        raw.push_str(" FAIL  src/api.test.ts > handles timeouts\nAssertionError: wrong status\n- Expected: 200\n+ Received: 403\n   at runner (node_modules/vitest/runner.js:1:1)\n");
        for i in 0..10 {
            raw.push_str(&format!("    at test{i} (src/api.ts:{i}:4)\n"));
        }
        raw.push_str("Tests: 1 failed, 960 passed\n");
        let display = fixture(
            Family::Developer,
            "vitest run",
            &raw,
            1,
            80,
            &[
                "FAIL  src/api.test.ts > handles timeouts",
                "AssertionError: wrong status",
                "- Expected: 200\n+ Received: 403",
                "at test4",
                "1 failed, 960 passed",
            ],
        );
        assert!(!display.contains("node_modules") && !display.contains("at test5"));
        npm.push_str("npm WARN ERESOLVE overriding peer dependency\nadded 240 packages, and audited 241 packages in 4s\n34 packages are looking for funding\nfound 0 vulnerabilities\n");
        fixture(
            Family::Generic,
            "npm install",
            &npm,
            0,
            80,
            &[
                "npm WARN ERESOLVE overriding peer dependency",
                "ok: installed 240 packages in 4s",
            ],
        );
    }

    #[test]
    fn pytest_traceback_go_timings_and_other_toolchains() {
        let mut py="================ test session starts ================\nplatform win32 -- Python 3.12.4\ncollected 241 items\n".to_owned();
        let mut go = String::new();
        for i in 0..240 {
            py.push_str(&format!("tests/test_app.py::test_{i} PASSED  [ 42%]\n"));
            go.push_str(&format!(
                "=== RUN   TestRecord{i}\n--- PASS: TestRecord{i} (0.02s)\n"
            ));
        }
        py.push_str("FAILED tests/test_app.py::test_auth\nTraceback (most recent call last):\n  File \"/env/site-packages/pytest.py\", line 10\n  File \"tests/test_app.py\", line 49\nE   AssertionError: no token\nSKIP database\nEXECUTED auth\n=== 1 failed, 240 passed in 3.3s ===\n");
        let display = fixture(
            Family::Pytest,
            "pytest -vv",
            &py,
            1,
            80,
            &[
                "FAILED tests/test_app.py::test_auth",
                "Traceback",
                "tests/test_app.py\", line 49",
                "E   AssertionError: no token",
                "1 failed, 240 passed in 3.3s",
            ],
        );
        assert!(!display.contains("site-packages"));
        go.push_str("--- FAIL: TestRecordBad (0.01s)\n    record_test.go:26: wrong value\nFAIL\texample.org/record\t0.222s\nok  \texample.org/util\t0.011s\n");
        fixture(
            Family::Developer,
            "go test -v ./...",
            &go,
            1,
            80,
            &[
                "--- FAIL: TestRecordBad (0.01s)",
                "record_test.go:26: wrong value",
                "example.org/record\t0.222s",
                "example.org/util\t0.011s",
            ],
        );
        for (cmd, line) in [
            ("dotnet test", "Passed Library.Tests.Check [12 ms]"),
            (
                "mvn test",
                "[INFO] Downloading from central: https://example.org/dep.jar",
            ),
            ("gradle build", "> Task :server:compileJava UP-TO-DATE"),
            (
                "cmake --build .",
                "[ 42%] Building CXX object src/core.cc.o",
            ),
            ("ninja", "[31/45] Building C object lib/core.c.o"),
            ("ctest", "1/5 Test #1: parser ......... Passed 0.12 sec"),
            ("python -m unittest", "test_ok (app.Test) ... ok"),
            (
                "pip install",
                "Requirement already satisfied: urllib3 in .venv",
            ),
            ("bun test", "(pass) renders the form [13ms]"),
            ("jest", "PASS src/feature.spec.js"),
            (
                "swift test",
                "Test Case 'AppTests.testRoundTrip' passed (0.123 seconds).",
            ),
            ("deno test", "round trip ... ok (4ms)"),
            ("phpunit", "............................  100 / 100 (100%)"),
            (
                "sbt test",
                "[info] compiling 100 Scala sources to target/classes ...",
            ),
            ("cargo nextest run", "PASS [   0.015s] app::tests parse_ok"),
            ("node --test", "ok 12 - index finds keys"),
        ] {
            let raw = format!(
                "{}SKIP database\nEXECUTED feature\nFAILED parser\n",
                format!("{line}\n").repeat(220)
            );
            fixture(
                Family::Generic,
                cmd,
                &raw,
                1,
                80,
                &["SKIP database", "EXECUTED feature", "FAILED parser"],
            );
        }
    }
}

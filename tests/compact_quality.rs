use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

struct Fixture {
    temporary: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = compact_temp::tempdir();
        let home = temporary.path().join("home");
        let repo = temporary.path().join("repo");
        fs::create_dir(&home).unwrap();
        fs::create_dir_all(repo.join(".git")).unwrap();
        Self {
            temporary,
            home,
            repo,
        }
    }

    fn command(&self, storage: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_keel"));
        command.env_clear().current_dir(&self.repo);
        for name in ["PATH", "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        for name in [
            "HOME",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ] {
            command.env(name, &self.home);
        }
        command
            .env("KEEL_CEILING_DIRS", self.temporary.path())
            .env("KEEL_COMPACT_STORAGE", storage)
            // This suite reconstructs every source row from the 4.13 grammar.
            .env("KEEL_COMPACT_PROFILE", "balanced")
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("gitconfig-system"))
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    fn filter(&self, format: &str, input: &[u8], storage: &str) -> Vec<u8> {
        let mut child = self
            .command(storage)
            .args(["compact", "--format", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let output = std::thread::scope(|scope| {
            scope.spawn(move || stdin.write_all(input).unwrap());
            child.wait_with_output().unwrap()
        });
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        output.stdout
    }

    fn metadata(&self, arguments: &[&str]) -> Value {
        let output = self
            .command("full")
            .args(arguments)
            .arg("--json")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn human(&self, format: &str, input: &str) -> String {
        let output = String::from_utf8(self.filter(format, input.as_bytes(), "off")).unwrap();
        nonexpanding(format, input, &output);
        output
    }
}

fn nonexpanding(label: &str, input: &str, output: &str) {
    println!(
        "{label}: chars {} -> {}; bytes {} -> {}",
        input.chars().count(),
        output.chars().count(),
        input.len(),
        output.len()
    );
    assert!(output.chars().count() <= input.chars().count(), "{output}");
    assert!(output.len() <= input.len(), "{output}");
}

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
    let fixture = Fixture::new();
    let input = rg_context(path, 100);
    let output = fixture.human("rg", &input);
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
    let fixture = Fixture::new();
    let first = "synthetic repeated directory/first module.rs";
    let second = "synthetic repeated directory/第二 module.rs";
    let diagnostic = "rg: unreadable fixture: 权限不足 (os error 13)\n";
    let input = format!(
        "{}--\n{diagnostic}{}--\n{}",
        rg_context(first, 100),
        rg_context(second, 300),
        rg_context(first, 500)
    );
    let output = fixture.human("rg", &input);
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
    let fixture = Fixture::new();
    for input in [
        "12-before\n13:17:hit\n14-after\n--\n15:4:next\n",
        "123-45-context\n123:17:hit\n123-46-more\n",
        "file:12:payload:34:ambiguous\nfile-13-context:22:ambiguous\n",
        "x:1:a\nx:2:b\n",
    ] {
        assert_eq!(fixture.human("rg", input), input);
    }
    let path = "synthetic repeated directory/unambiguous file.rs";
    let ambiguous = "--\n12-bare before\n13:17:bare hit\n14-bare after\n";
    let input = format!("{}{ambiguous}", rg_context(path, 100));
    let output = fixture.human("rg", &input);
    assert!(output.ends_with(ambiguous), "{output}");
}

#[test]
fn git_short_status_retains_xy_branch_conflicts_and_rename_identity() {
    let fixture = Fixture::new();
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
    let output = fixture.human("git-status", &input);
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
    let fixture = Fixture::new();
    let input = format!(
        "diff --git a/module.rs b/module.rs\nindex 1111111..2222222 100644\n--- a/module.rs\n+++ b/module.rs\n@@ -1,43 +1,43 @@ fn first()\n{}-old value\n+new 值\n warning: repeated evidence\n warning: repeated evidence\n@@ -80,2 +80,2 @@ fn second()\n-previous\n+replacement\n unchanged\n",
        " unchanged ordinary context\n".repeat(40)
    );
    let output = fixture.human("git-diff", &input);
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
    let fixture = Fixture::new();
    let input = "diff --git a/old.bin b/new.bin\nsimilarity index 100%\nrename from old.bin\nrename to new.bin\ndiff --git a/image.bin b/image.bin\nold mode 100644\nnew mode 100755\nindex 3333333..4444444\nBinary files a/image.bin and b/image.bin differ\nerror: synthetic patch diagnostic\n";
    let output = fixture.human("git-diff", input);
    ordered(&output, &input.lines().collect::<Vec<_>>());
}

#[test]
fn git_diffstat_preserves_file_identity_counts_and_binary_markers() {
    let fixture = Fixture::new();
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
    let output = fixture.human("git-diff", &input);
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
    let fixture = Fixture::new();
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
    let output = fixture.human("git-log", &input);
    ordered(
        &output,
        &details.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    assert!(output.contains("Synthetic Person <fixture@example.invalid>"));
    assert!(output.contains("Thu Jan 1 00:00:00 2026 +0000"));
    shrinks(&input, &output);
}

#[test]
fn routine_logs_keep_repeated_diagnostics_proof_totals_and_order() {
    let fixture = Fixture::new();
    let routine = "waiting for synthetic fixture response\n";
    let evidence = "warning: retry budget nearly exhausted\nwarning: retry budget nearly exhausted\n错误：读取失败\n错误：读取失败\n  at fixture.rs:42:17\nEXECUTED 7 local cases\nSKIP 2 unavailable targets\ntest result: FAILED. 6 passed; 1 failed; 2 ignored\n[timed out after 1200ms]\n[command exited with code 43]\n";
    let input = format!("{}{evidence}tail checkpoint\n", routine.repeat(40));
    let output = fixture.human("log", &input);
    let mut details = vec![routine.trim_end()];
    details.extend(evidence.lines());
    details.push("tail checkpoint");
    ordered(&output, &details);
    assert!(
        output.contains("39") || output.contains("40"),
        "missing repeat count: {output}"
    );
    shrinks(&input, &output);
}

#[test]
fn short_machine_and_unsafe_inputs_stay_byte_exact_for_human_formats() {
    let fixture = Fixture::new();
    for format in ["rg", "git-status", "git-diff", "git-log", "log"] {
        for input in [
            "短い\n",
            "x\nx\n",
            "{\"rows\":[\"重复\",\"重复\"]}\r\n",
            "{\"event\":1}\n{\"event\":2}\n",
            "path\0data\0",
            "ordinary\u{1b}[2Junsafe\nordinary\u{1b}[2Junsafe\n",
            "progress\rrewritten\n",
        ] {
            assert_eq!(
                fixture.filter(format, input.as_bytes(), "off"),
                input.as_bytes(),
                "{format}: {input:?}"
            );
        }
        assert_eq!(
            fixture.filter(format, b"invalid\xff\n", "off"),
            b"invalid\xff\n"
        );
    }
}

#[test]
fn reduced_crlf_unicode_output_recovers_exact_bytes_and_meter_denominators() {
    let fixture = Fixture::new();
    let input = rg_context("synthetic long directory/恢复 文件.rs", 100).replace('\n', "\r\n");
    let output = String::from_utf8(fixture.filter("rg", input.as_bytes(), "full")).unwrap();
    nonexpanding("recovery", &input, &output);
    let items = fixture.metadata(&["output", "list"]);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["partial"], false);
    let identity = items[0]["outputId"].as_str().unwrap();
    let recovered = fixture
        .command("full")
        .args(["output", "show", identity, "--full"])
        .output()
        .unwrap();
    assert!(recovered.status.success(), "{recovered:?}");
    assert_eq!(recovered.stdout, input.as_bytes());
    let gain = fixture.metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 1);
    assert_eq!(gain["totals"]["inputChars"], input.chars().count());
    assert_eq!(gain["totals"]["outputChars"], output.chars().count());
    rg_evidence(
        &output.replace("\r\n", "\n"),
        "synthetic long directory/恢复 文件.rs",
        100,
    );
    shrinks(&input, &output);
}

fn check_without_payload(mode: &str) {
    let fixture = Fixture::new();
    let input = rg_context("synthetic long directory/no payload 文件.rs", 100);
    let output = String::from_utf8(fixture.filter("rg", input.as_bytes(), mode)).unwrap();
    nonexpanding(mode, &input, &output);
    rg_evidence(&output, "synthetic long directory/no payload 文件.rs", 100);
    assert_eq!(fixture.metadata(&["output", "list"]), serde_json::json!([]));
    let gain = fixture.metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], usize::from(mode == "counts"));
    if mode == "counts" {
        assert_eq!(gain["totals"]["inputChars"], input.chars().count());
        assert_eq!(gain["totals"]["outputChars"], output.chars().count());
    }
    shrinks(&input, &output);
}

#[test]
fn counts_keeps_display_evidence_and_metering_without_recoverable_payloads() {
    check_without_payload("counts");
}

#[test]
fn off_keeps_display_evidence_without_metering_or_recoverable_payloads() {
    check_without_payload("off");
}

#[test]
fn full_recovery_after_adjacent_match_reduction_is_byte_exact() {
    let fixture = Fixture::new();
    let path = "synthetic long directory/exact 恢复 文件.rs";
    let input = (100..132)
        .map(|line| format!("{path}:{line}:17:hit {line} 🦀\r\n"))
        .collect::<String>();
    let output = String::from_utf8(fixture.filter("rg", input.as_bytes(), "full")).unwrap();
    nonexpanding("adjacent-recovery", &input, &output);
    shrinks(&input, &output);
    let items = fixture.metadata(&["output", "list"]);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["partial"], false);
    let identity = items[0]["outputId"].as_str().unwrap();
    let recovered = fixture
        .command("full")
        .args(["output", "show", identity, "--full"])
        .output()
        .unwrap();
    assert!(recovered.status.success(), "{recovered:?}");
    assert_eq!(recovered.stdout, input.as_bytes());
    let gain = fixture.metadata(&["gain", "--project"]);
    assert_eq!(gain["totals"]["runs"], 1);
    assert_eq!(gain["totals"]["recoveredRuns"], 1);
    assert_eq!(gain["totals"]["inputChars"], input.chars().count());
    assert_eq!(gain["totals"]["outputChars"], output.chars().count());
}

#[test]
fn repeated_non_english_diagnostics_are_not_routine_log_duplicates() {
    let fixture = Fixture::new();
    let diagnostic = "错误：本地样例读取失败";
    let input = format!(
        "{}{}  at fixture.rs:42:17\nSKIP 2 unavailable targets\nEXECUTED 7 local cases\n",
        "waiting for synthetic response\n".repeat(40),
        format!("{diagnostic}\n").repeat(12)
    );
    let output = fixture.human("log", &input);
    assert_eq!(output.matches(diagnostic).count(), 12, "{output}");
    ordered(
        &output,
        &[
            diagnostic,
            "  at fixture.rs:42:17",
            "SKIP 2 unavailable targets",
            "EXECUTED 7 local cases",
        ],
    );
    shrinks(&input, &output);
}

#[test]
fn unavailable_storage_does_not_change_reduced_display() {
    let mut fixture = Fixture::new();
    fixture.home = fixture.temporary.path().join("blocked-storage");
    fs::write(&fixture.home, b"synthetic regular file").unwrap();
    let input = (100..132)
        .map(|line| format!("synthetic long directory/module.rs:{line}:17:hit {line} 界\n"))
        .collect::<String>();
    let without_storage = fixture.filter("rg", input.as_bytes(), "off");
    let with_storage = fixture.filter("rg", input.as_bytes(), "full");
    assert_eq!(with_storage, without_storage);
    let output = String::from_utf8(with_storage).unwrap();
    nonexpanding("unavailable-storage", &input, &output);
    shrinks(&input, &output);
    assert!(fixture.home.is_file());
}

fn native_tool(fixture: &Fixture) -> PathBuf {
    let source = fixture.temporary.path().join("synthetic_tool.rs");
    let binary = fixture
        .temporary
        .path()
        .join(format!("rg{}", std::env::consts::EXE_SUFFIX));
    fs::write(&source, r#"
use std::{fs, io::{self, Write}};
fn main() {
    let expected = fs::read_to_string("expected").unwrap();
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), expected.lines().collect::<Vec<_>>());
    fs::OpenOptions::new().create(true).append(true).open("calls").unwrap().write_all(b"x").unwrap();
    io::stdout().write_all(&fs::read("stdout").unwrap()).unwrap();
    io::stdout().flush().unwrap();
    io::stderr().write_all(&fs::read("stderr").unwrap()).unwrap();
    io::stderr().flush().unwrap();
    std::process::exit(43);
}
"#).unwrap();
    let output = Command::new("rustc")
        .current_dir(fixture.temporary.path())
        .args(["--edition", "2024"])
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    binary
}

fn run_tool(
    fixture: &Fixture,
    binary: &Path,
    arguments: &[&str],
    stdout: &[u8],
    stderr: &[u8],
) -> Output {
    fs::write(fixture.repo.join("expected"), arguments.join("\n")).unwrap();
    fs::write(fixture.repo.join("stdout"), stdout).unwrap();
    fs::write(fixture.repo.join("stderr"), stderr).unwrap();
    let before = fs::read(fixture.repo.join("calls"))
        .unwrap_or_default()
        .len();
    let output = fixture
        .command("full")
        .args(["run", "--compact", "--"])
        .arg(binary)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(43), "{output:?}");
    assert_eq!(
        fs::read(fixture.repo.join("calls")).unwrap().len(),
        before + 1
    );
    assert_eq!(output.stderr, stderr);
    output
}

#[test]
fn native_child_reduction_preserves_exit_stderr_and_single_execution() {
    let fixture = Fixture::new();
    let binary = native_tool(&fixture);
    let path = "synthetic long repeated directory/module.rs";
    let input = (100..132)
        .map(|line| format!("{path}:{line}:17:hit {line}\n"))
        .collect::<String>();
    let stderr = "warning: repeated\r\nwarning: repeated\r\n错误：synthetic failure\r\nSKIP unavailable target\r\n";
    let result = run_tool(
        &fixture,
        &binary,
        &["-n", "hit", "."],
        input.as_bytes(),
        stderr.as_bytes(),
    );
    let output = String::from_utf8(result.stdout).unwrap();
    nonexpanding("native-rg", &input, &output);
    ordered(&output, &[path, ":100:17:hit 100", ":131:17:hit 131"]);
    shrinks(&input, &output);
}

#[test]
fn machine_command_options_bypass_human_compaction_and_measurement() {
    let fixture = Fixture::new();
    let binary = native_tool(&fixture);
    let git = fixture
        .temporary
        .path()
        .join(format!("git{}", std::env::consts::EXE_SUFFIX));
    fs::copy(&binary, &git).unwrap();
    let input = rg_context("synthetic long directory/bypass module.rs", 100);
    for (tool, arguments) in [
        (&binary, vec!["--json", "hit", "."]),
        (&binary, vec!["--null", "hit", "."]),
        (&git, vec!["status", "--porcelain=v1"]),
        (&git, vec!["status", "--porcelain=v2", "-z"]),
        (&git, vec!["diff", "--numstat"]),
        (&git, vec!["log", "--format=%H%x00%s"]),
    ] {
        let output = run_tool(
            &fixture,
            tool,
            &arguments,
            input.as_bytes(),
            b"diagnostic\r\n",
        );
        assert_eq!(output.stdout, input.as_bytes(), "{arguments:?}");
    }
    for machine in [
        b"{\"event\":\"synthetic\"}\r\n".as_slice(),
        b"path\0record\0",
    ] {
        let output = run_tool(&fixture, &binary, &["-n", "hit", "."], machine, b"");
        assert_eq!(output.stdout, machine);
    }
    assert_eq!(fixture.metadata(&["output", "list"]), serde_json::json!([]));
    assert_eq!(
        fixture.metadata(&["gain", "--project"])["totals"]["runs"],
        0
    );
}

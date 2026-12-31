use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "support/compact_temp.rs"]
mod compact_temp;

const PROFILES: [&str; 4] = ["safe", "balanced", "aggressive", "full"];
const STDERR: &str = "warning: synthetic child diagnostic 界\r\n";
const MATCH: &str = "return queue.pending_for_worker(task_id);";
const FILE: &str = r"C:\synthetic workspace\search-32\模块 12-34.rs";
const DIR: &str = "services/shared/components/dispatch/";
const MODULE: &str = "example.invalid/team/project/internal/";

struct Project {
    root: tempfile::TempDir,
    repo: PathBuf,
    home: PathBuf,
}

impl Project {
    fn new() -> Self {
        let root = compact_temp::tempdir();
        let repo = root.path().join("repo");
        let home = root.path().join("home");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir(&home).unwrap();
        Self { root, repo, home }
    }

    fn keel(&self, profile: Option<&str>, storage: &str) -> Command {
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
            "TMPDIR",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GEMINI_CLI_HOME",
        ] {
            command.env(name, &self.home);
        }
        if let Some(profile) = profile {
            command.env("KEEL_COMPACT_PROFILE", profile);
        }
        command
            .env("KEEL_CEILING_DIRS", self.root.path())
            .env("KEEL_COMPACT_STORAGE", storage)
            .env("KEEL_COMPACT_AUTO_SYNC", "off")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.join("global.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.home.join("system.gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    fn read(&self, args: &[&str]) -> Vec<u8> {
        let result = self.keel(None, "full").args(args).output().unwrap();
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "keel {}: {} {}",
            args[0],
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.read(&[args, &["--json"]].concat())).unwrap()
    }

    fn recovered(&self) -> Value {
        self.json(&["gain", "--project"])["totals"]["recoveredRuns"].take()
    }

    fn filter(&self, profile: Option<&str>, storage: &str, format: &str, input: &[u8]) -> Vec<u8> {
        let mut child = self
            .keel(profile, storage)
            .args(["compact", "--format", format])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        let result = std::thread::scope(|scope| {
            scope.spawn(move || {
                for piece in input.chunks(8192) {
                    pipe.write_all(piece).unwrap();
                }
            });
            child.wait_with_output().unwrap()
        });
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{format}: {} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }

    fn run(&self, profile: Option<&str>, binary: &Path, args: &[&str], input: &str) -> Vec<u8> {
        fs::write(self.repo.join("out"), input).unwrap();
        fs::write(self.repo.join("err"), STDERR).unwrap();
        fs::write(self.repo.join("args"), args.join("\n")).unwrap();
        let result = self
            .keel(profile, "full")
            .args(["run", "--compact", "--"])
            .arg(binary)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(43));
        assert_eq!(result.stderr, STDERR.as_bytes());
        self.once();
        result.stdout
    }

    fn once(&self) {
        assert_eq!(fs::read(self.repo.join("calls")).unwrap(), b"1");
    }
}

fn native_tools() -> tempfile::TempDir {
    let directory = compact_temp::tempdir();
    let source = directory.path().join("emit.rs");
    fs::write(
        &source,
        r#"
use std::{fs, io::{self, Write}};
fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.join("\n"), fs::read_to_string("args").unwrap());
    let mut calls = fs::OpenOptions::new().create(true).append(true).open("calls").unwrap();
    calls.write_all(b"1").unwrap();
    io::stdout().write_all(&fs::read("out").unwrap()).unwrap();
    io::stdout().flush().unwrap();
    io::stderr().write_all(&fs::read("err").unwrap()).unwrap();
    io::stderr().flush().unwrap();
    std::process::exit(43);
}
"#,
    )
    .unwrap();
    let binary = directory
        .path()
        .join("emit")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let status = Command::new("rustc")
        .current_dir(directory.path())
        .args(["--edition", "2024"])
        .arg(source)
        .arg("-o")
        .arg(&binary)
        .status()
        .unwrap();
    assert!(status.success());
    for name in ["go", "docker", "rg"] {
        fs::copy(
            &binary,
            directory
                .path()
                .join(name)
                .with_extension(std::env::consts::EXE_EXTENSION),
        )
        .unwrap();
    }
    directory
}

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

impl Case {
    fn display(&self, project: &Project, profile: Option<&str>, tools: &Path) -> String {
        let bytes = match self.source {
            Source::Filter(format) => {
                project.filter(profile, "full", format, self.input.as_bytes())
            }
            Source::Native(name, args) => {
                let binary = tools
                    .join(name)
                    .with_extension(std::env::consts::EXE_EXTENSION);
                project.run(profile, &binary, args, &self.input)
            }
        };
        String::from_utf8(bytes).unwrap()
    }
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

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    cases: usize,
    input_chars: usize,
    output_chars: usize,
    input_bytes: usize,
    output_bytes: usize,
    growth_chars: usize,
    growth_bytes: usize,
    reduced_cases: usize,
    unchanged_cases: usize,
    hits: usize,
    evidence_failures: usize,
    recoverable: usize,
    successful_recoveries: usize,
    delivery_chars: usize,
    delivery_bytes: usize,
}

impl Totals {
    fn record(&mut self, input: &str, output: &str, evidence: bool, delivery: Option<&str>) {
        let before = input.chars().count();
        let after = output.chars().count();
        self.cases += 1;
        self.input_chars += before;
        self.output_chars += after;
        self.input_bytes += input.len();
        self.output_bytes += output.len();
        self.growth_chars += after.saturating_sub(before);
        self.growth_bytes += output.len().saturating_sub(input.len());
        self.reduced_cases += usize::from(after < before && output.len() < input.len());
        self.unchanged_cases += usize::from(input == output);
        self.hits += usize::from(evidence && after < before && output.len() < input.len());
        self.evidence_failures += usize::from(!evidence);
        if let Some(delivered) = delivery {
            self.recoverable += 1;
            self.successful_recoveries += usize::from(delivered == input);
            self.delivery_chars += delivered.chars().count();
            self.delivery_bytes += delivered.len();
        }
    }

    fn summary(&self) -> Value {
        let mut summary = serde_json::to_value(self).unwrap();
        summary["reduction"] = json!(1.0 - self.output_chars as f64 / self.input_chars as f64);
        summary["byteReduction"] = json!(1.0 - self.output_bytes as f64 / self.input_bytes as f64);
        summary
    }
}

#[test]
fn profile_matrix() {
    let tools = native_tools();
    let cases = corpus();
    let mut failures = Vec::new();
    for profile in PROFILES {
        let mut totals = Totals::default();
        let mut families = BTreeMap::<&str, Totals>::new();
        for case in &cases {
            let project = Project::new();
            let display = case.display(&project, Some(profile), tools.path());
            let stderr = if matches!(case.source, Source::Native(..)) {
                STDERR
            } else {
                ""
            };
            let input = format!("{}{stderr}", case.input);
            let output = format!("{display}{stderr}");
            let evidence =
                (case.check)(&case.input, &display) && (profile != "full" || input == output);
            let mut check = |success: bool, why: &str| {
                if !success {
                    failures.push(format!("{profile}/{}: {why}", case.name));
                }
            };
            check(evidence, "display evidence or full passthrough");
            check(
                output.len() <= input.len() && output.chars().count() <= input.chars().count(),
                "growth",
            );
            if matches!(profile, "balanced" | "aggressive") && matches!(case.name, "context" | "xy")
            {
                check(
                    output.len() < input.len() && output.chars().count() < input.chars().count(),
                    "profitable case unchanged",
                );
            }
            let items = project.json(&["output", "list"]);
            let entries = items.as_array().unwrap();
            let gain = project.json(&["gain", "--project"]);
            let counts = &gain["totals"];
            if case.family == "machine" {
                check(entries.is_empty() && counts["runs"] == 0, "machine capture");
            } else if profile != "full" && case.family != "fallback" {
                check(entries.len() == 1, "missing original");
            }
            let delivery = entries.first().map(|entry| {
                check(
                    entries.len() == 1 && entry["partial"] == false && entry["redacted"] == false,
                    "incomplete or duplicate capture",
                );
                check(
                    counts["runs"] == 1
                        && counts["inputChars"] == input.chars().count()
                        && counts["outputChars"] == output.chars().count(),
                    "meter mismatch",
                );
                let id = entry["outputId"].as_str().unwrap();
                let bytes = project.read(&["output", "show", id, "--full"]);
                check(bytes == input.as_bytes(), "original differs");
                String::from_utf8(bytes).unwrap()
            });
            if !stderr.is_empty() {
                project.once();
            }
            for bucket in [&mut totals, families.entry(case.family).or_default()] {
                bucket.record(&input, &output, evidence, delivery.as_deref());
            }
            if profile == "safe" {
                check(
                    case.display(&Project::new(), Some("unexpected-value"), tools.path())
                        == display,
                    "profile fallback differs",
                );
            }
        }
        let families = families
            .into_iter()
            .map(|(family, counts)| (family, counts.summary()))
            .collect::<BTreeMap<_, _>>();
        println!(
            "{}",
            json!({"suite": "compact_bench", "profile": profile, "totals": totals.summary(), "families": families})
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn repeated_numbered_matches_improve_without_storage() {
    let input = numbered();
    for storage in ["off", "counts"] {
        let project = Project::new();
        let display = project.filter(Some("aggressive"), storage, "rg", input.as_bytes());
        let output = String::from_utf8(display).unwrap();
        println!(
            "{}",
            json!({"suite":"numbered_matches", "profile":"aggressive", "storage":storage,
                "inputBytes":input.len(), "outputBytes":output.len()})
        );
        assert!(preserves_numbered(&input, &output));
        assert!(
            output.len() < input.len() && output.chars().count() < input.chars().count(),
            "{storage} numbered matches unchanged, {} -> {} bytes",
            input.len(),
            output.len()
        );
    }
}

#[test]
fn counts_and_off_never_publish_or_leave_payloads() {
    let input = context();
    for mode in ["counts", "off"] {
        let project = Project::new();
        let display = project.filter(Some("aggressive"), mode, "rg", input.as_bytes());
        let output = String::from_utf8(display).unwrap();
        assert!(preserves_context(&input, &output));
        assert_eq!(project.json(&["output", "list"]), json!([]));
        let gain = project.json(&["gain", "--project"]);
        let counts = &gain["totals"];
        assert_eq!(counts["runs"], usize::from(mode == "counts"));
        if mode == "counts" {
            assert_eq!(counts["inputChars"], input.chars().count());
            assert_eq!(counts["outputChars"], output.chars().count());
        }
        for entry in walkdir::WalkDir::new(&project.home) {
            let entry = entry.unwrap();
            if entry.file_type().is_file() {
                assert!(!entry.file_name().to_string_lossy().starts_with("output-"));
                let bytes = fs::read(entry.path()).unwrap();
                assert!(
                    !bytes
                        .windows(FILE.len())
                        .any(|piece| piece == FILE.as_bytes())
                );
            }
        }
    }
}

#[test]
fn oversized_records_and_invalid_bytes_pass_through() {
    let long = format!(
        "{}🦀{}\r\nerror: tail 界",
        "x".repeat(8191),
        "文".repeat(90_000)
    );
    for profile in PROFILES {
        let project = Project::new();
        let raw = project.filter(Some(profile), "full", "log", long.as_bytes());
        assert!(raw == long.as_bytes(), "{profile} oversized line");
        let items = project.json(&["output", "list"]);
        if let Some(id) = items[0]["outputId"].as_str() {
            assert!(project.read(&["output", "show", id, "--full"]) == raw);
        } else {
            assert_eq!(profile, "full");
        }
        for input in [b"invalid\xfftext\n".as_slice(), b"escape\x1b[2J\n"] {
            assert_eq!(project.filter(Some(profile), "off", "log", input), input);
        }
    }
}

const ORIGINAL: &str =
    "start\r\nerror: [x].* first 界\r\ninfo: x second\ninfo: [x].* third 🦀\r\nerror: final";
const MATCHED: &str = "error: [x].* first 界\r\ninfo: [x].* third 🦀\r\n";
const ERRORS: &str = "error: [x].* first 界\r\nerror: final";

fn save(project: &Project, input: &str) -> String {
    project.filter(Some("balanced"), "full", "log", input.as_bytes());
    let items = project.json(&["output", "list"]);
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(project.recovered(), 0);
    items[0]["outputId"].as_str().unwrap().to_owned()
}

fn selections(selectors: &[(&[&str], &str)]) {
    let project = Project::new();
    let id = save(&project, ORIGINAL);
    let mut credited = false;
    for &(selector, expected) in selectors {
        let args = [&["output", "show", &id][..], selector].concat();
        assert_eq!(project.read(&args), expected.as_bytes());
        credited |= !expected.is_empty();
        assert_eq!(project.recovered(), usize::from(credited));
        let shown = project.json(&args);
        assert_eq!(shown["text"], expected);
        assert_eq!(shown["partial"], false);
        assert_eq!(shown["redacted"], false);
        assert_eq!(project.recovered(), usize::from(credited));
    }
}

#[test]
fn inclusive_lines_and_full_share_one_recovery() {
    selections(&[
        (
            &["--lines", "2:3"],
            "error: [x].* first 界\r\ninfo: x second\n",
        ),
        (&["--full"], ORIGINAL),
    ]);
}

#[test]
fn literal_matches_return_original_records_and_credit_first_delivery_once() {
    selections(&[
        (&["--match", "absent"], ""),
        (&["--match", "[x].*"], MATCHED),
        (&["--errors"], ERRORS),
        (&["--full"], ORIGINAL),
    ]);
}

#[test]
fn errors_select_only_diagnostics_and_never_credit_an_empty_result() {
    for (input, expected) in [(ORIGINAL, ERRORS), ("start\r\ninfo: ready\n", "")] {
        let project = Project::new();
        let id = save(&project, input);
        for _ in 0..2 {
            assert_eq!(
                project.read(&["output", "show", &id, "--errors"]),
                expected.as_bytes()
            );
            assert_eq!(project.recovered(), usize::from(!expected.is_empty()));
        }
    }
}

#[test]
fn selectors_search_originals_even_when_display_folds_records() {
    let project = Project::new();
    let repeated = "queue waiting for synthetic response\r\n".repeat(24);
    let input = format!("{repeated}error: timeout at queue.rs:51:12\r\n");
    let display = project.filter(Some("balanced"), "full", "log", input.as_bytes());
    assert!(display.len() < input.len());
    let items = project.json(&["output", "list"]);
    let id = items[0]["outputId"].as_str().unwrap();
    let result = project.read(&["output", "show", id, "--match", "queue waiting"]);
    assert_eq!(result, repeated.as_bytes());
    assert_eq!(project.recovered(), 1);
    assert_eq!(
        project.read(&["output", "show", id, "--errors"]),
        b"error: timeout at queue.rs:51:12\r\n"
    );
    assert_eq!(project.recovered(), 1);
}

mod cross_file {
    use super::Project;
    use std::fmt::Write;

    const PATHS: &str = "[rg :N: -N- = same path]";
    const BODIES: &str = "[rg @N=body defines; @N repeats body]";
    const FIRST: &str =
        "    let rendering = palette.compose_layers(&foreground, \"青空 🦀\", blend_mode);  ";
    const SECOND: &str =
        "    return organizer.merge_sections(&catalog, \"章節\", listing_order, annotations); ";

    fn paired_hits() -> String {
        let mut hits = String::new();
        for index in 0..16 {
            let path = format!("src/components/handler{index}.rs");
            let ending = if index == 15 { "" } else { "\r\n" };
            write!(hits, "{path}:0007:09:{FIRST}\r\n{path}:14:{SECOND}{ending}").unwrap();
        }
        hits
    }

    fn lone_hits() -> String {
        let mut hits = String::new();
        for index in 0..16 {
            let body = if index % 2 == 0 { FIRST } else { SECOND };
            let location = if index % 3 == 0 { "0012:07" } else { "29" };
            let ending = if index % 4 == 2 { "\r\n" } else { "\n" };
            write!(hits, "src/组件/unit{index}.rs:{location}:{body}{ending}").unwrap();
        }
        hits
    }

    fn decimal(value: &str) -> bool {
        !value.is_empty() && value.bytes().all(|digit| digit.is_ascii_digit())
    }

    fn marker(value: &str) -> Option<&str> {
        value
            .strip_prefix('@')
            .filter(|rest| rest.as_bytes().first().is_some_and(u8::is_ascii_digit))
    }

    fn restore(display: &str) -> Option<String> {
        let mut rows = display.split_inclusive('\n');
        let first = rows.next()?;
        let ending = if first.ends_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let paths = first.strip_suffix(ending)? == PATHS;
        let legend = if paths { rows.next()? } else { first };
        if legend.strip_suffix(ending)? != BODIES {
            return None;
        }
        let mut definitions = Vec::new();
        let mut referenced = Vec::new();
        let mut previous = None;
        let mut restored = String::new();
        for (index, row) in rows.enumerate() {
            let text = row
                .strip_suffix("\r\n")
                .or_else(|| row.strip_suffix('\n'))
                .unwrap_or(row);
            let terminator = &row[text.len()..];
            if index == 0 && terminator != ending {
                return None;
            }
            let (file, rest) = text.split_once(':')?;
            if file.is_empty() {
                if !paths {
                    return None;
                }
            } else {
                previous = Some(file);
            }
            let (line, rest) = rest.split_once(':')?;
            if !decimal(line) {
                return None;
            }
            let body = match rest.split_once(':') {
                Some((column, body)) if decimal(column) => body,
                _ => rest,
            };
            let prefix = &text[file.len()..text.len() - body.len()];
            restored.push_str(previous?);
            restored.push_str(prefix);
            if let Some(reference) = marker(body) {
                let (number, literal) = match reference.split_once('=') {
                    Some((number, literal)) => (number, Some(literal)),
                    None => (reference, None),
                };
                let id = number.parse::<usize>().ok()?;
                if !(1..=128).contains(&id) || number != id.to_string() {
                    return None;
                }
                if let Some(literal) = literal {
                    if id != definitions.len() + 1
                        || literal.is_empty()
                        || definitions.contains(&literal)
                        || marker(literal).is_some()
                    {
                        return None;
                    }
                    definitions.push(literal);
                    referenced.push(false);
                } else {
                    *referenced.get_mut(id - 1)? = true;
                }
                restored.push_str(definitions[id - 1]);
            } else {
                restored.push_str(body);
            }
            restored.push_str(terminator);
        }
        (!definitions.is_empty() && referenced.into_iter().all(|used| used)).then_some(restored)
    }

    fn check_display(input: &str, display: &str, paired: bool) {
        let expected = if paired {
            format!(
                "{PATHS}\r\n{BODIES}\r\nsrc/components/handler0.rs:0007:09:@1={FIRST}\r\n:14:@2={SECOND}\r\n"
            )
        } else {
            format!(
                "{BODIES}\nsrc/组件/unit0.rs:0012:07:@1={FIRST}\nsrc/组件/unit1.rs:29:@2={SECOND}\n"
            )
        };
        assert!(
            display.starts_with(&expected),
            "missing ordered legends or definitions"
        );
        assert_eq!(display.matches(FIRST).count(), 1);
        assert_eq!(display.matches(SECOND).count(), 1);
        let mut rows = display.lines().skip(if paired { 2 } else { 1 });
        for (index, original) in input.lines().enumerate() {
            let (literal, id) = if index % 2 == 0 {
                (FIRST, 1)
            } else {
                (SECOND, 2)
            };
            let location = original.strip_suffix(literal).unwrap();
            let location = if paired && index % 2 == 1 {
                &location[location.find(':').unwrap()..]
            } else {
                location
            };
            let definition = if index < 2 {
                format!("={literal}")
            } else {
                String::new()
            };
            assert_eq!(rows.next().unwrap(), format!("{location}@{id}{definition}"));
        }
        assert!(rows.next().is_none());
        assert!(
            restore(display).as_deref() == Some(input),
            "reference expansion changed original bytes"
        );
        assert!(display.len() < input.len() && display.chars().count() < input.chars().count());
    }

    fn compare_profiles(input: &str, paired: bool) {
        let control = render(input, "safe");
        let mut displays = Vec::new();
        for profile in ["balanced", "aggressive"] {
            let bytes = Project::new().filter(Some(profile), "off", "rg", input.as_bytes());
            let display = String::from_utf8(bytes).unwrap();
            println!(
                "{}",
                serde_json::json!({
                    "suite": "rg_cross_file",
                    "layout": if paired { "paired" } else { "lone" },
                    "profile": profile,
                    "inputChars": input.chars().count(),
                    "inputBytes": input.len(),
                    "safeChars": control.chars().count(),
                    "safeBytes": control.len(),
                    "outputChars": display.chars().count(),
                    "outputBytes": display.len(),
                    "references": display.contains(BODIES),
                    "restored": restore(&display).as_deref() == Some(input),
                })
            );
            displays.push(display);
        }
        for display in &displays {
            check_display(input, display, paired);
            assert!(
                display.len() < control.len() && display.chars().count() < control.chars().count()
            );
        }
        assert!(
            displays.windows(2).all(|pair| pair[0] == pair[1]),
            "non-deterministic definitions"
        );
    }

    #[test]
    fn paired_paths_restore_columns_whitespace_and_missing_final_newline() {
        compare_profiles(&paired_hits(), true);
    }

    #[test]
    fn one_hit_per_path_needs_only_the_reference_legend() {
        compare_profiles(&lone_hits(), false);
    }

    fn render(input: &str, profile: &str) -> String {
        let bytes = Project::new().filter(Some(profile), "off", "rg", input.as_bytes());
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn public_decoder_preserves_location_bytes_and_rejects_invalid_references() {
        let standalone = format!("{BODIES}\n脚本/a.rs:0004:03:@1=palette=青  \nb.rs:7:@1\r\n");
        let original = "脚本/a.rs:0004:03:palette=青  \nb.rs:7:palette=青  \r\n";
        assert_eq!(restore(&standalone).as_deref(), Some(original));
        let rows = "src/a.rs:0007:09:@1=δ=x  \r\n:14:@2=文字\nsrc/b.rs:11:@1\n:023:7:@2";
        let encoded = format!("{PATHS}\r\n{BODIES}\r\n{rows}");
        let expected =
            "src/a.rs:0007:09:δ=x  \r\nsrc/a.rs:14:文字\nsrc/b.rs:11:δ=x  \nsrc/b.rs:023:7:文字";
        assert_eq!(restore(&encoded).as_deref(), Some(expected));
        for damaged in [
            standalone.replace("b.rs:7:", ":7:"),
            standalone.replacen("青  \n", "青  \r\n", 1),
            encoded.replace(&format!("{PATHS}\r\n"), ""),
            encoded.replace(BODIES, PATHS),
            encoded.replace("src/a.rs", ""),
            encoded.replace("@1=δ=x  ", "@1"),
            encoded.replace("@2=文字", "@1=文字"),
            encoded.replace("@2=文字", "@2=@1"),
            encoded.replace("@1\n", "@1 \n"),
            encoded.replace("@2=文字", "@3=文字"),
            encoded.replace("@2", "@02"),
            encoded.replace("@2", "@129"),
            encoded.replace("@1", "@0"),
        ] {
            assert!(restore(&damaged).is_none());
        }
        for damaged in [
            encoded.replace("09:", "9:"),
            encoded.replace("0007:", "7:"),
            encoded.replace("δ=x  ", "δ=x "),
            encoded.replace("@1\n", "@1\r\n"),
            format!("{encoded}\n"),
        ] {
            assert_ne!(restore(&damaged).as_deref(), Some(expected));
        }
    }

    #[test]
    fn storage_changes_retention_without_changing_the_display() {
        let input = paired_hits();
        let mut displays = Vec::new();
        for storage in ["off", "counts", "full"] {
            let project = Project::new();
            let bytes = project.filter(Some("balanced"), storage, "rg", input.as_bytes());
            let display = String::from_utf8(bytes).unwrap();
            let items = project.json(&["output", "list"]);
            let gain = project.json(&["gain", "--project"]);
            let counts = &gain["totals"];
            assert_eq!(counts["runs"], usize::from(storage != "off"));
            if storage != "off" {
                assert_eq!(counts["inputChars"], input.chars().count());
                assert_eq!(counts["outputChars"], display.chars().count());
            }
            if storage == "full" {
                assert_eq!(items.as_array().unwrap().len(), 1);
                assert_eq!(items[0]["partial"], false);
                assert_eq!(items[0]["redacted"], false);
                let id = items[0]["outputId"].as_str().unwrap();
                assert_eq!(project.recovered(), 0);
                for _ in 0..2 {
                    let original = project.read(&["output", "show", id, "--full"]);
                    assert!(original == input.as_bytes());
                    assert_eq!(project.recovered(), 1);
                }
            } else {
                assert!(items.as_array().unwrap().is_empty());
            }
            displays.push(display);
        }
        assert!(displays.windows(2).all(|pair| pair[0] == pair[1]));
        check_display(&input, &displays[0], true);
    }

    #[test]
    fn safe_unknown_full_and_machine_data_bypass_references() {
        for input in [lone_hits(), paired_hits()] {
            let safe = render(&input, "safe");
            assert!(!safe.contains(BODIES));
            assert!(render(&input, "unrecognized") == safe);
            assert!(render(&input, "full") == input);
            let json = serde_json::json!({"matches": input}).to_string();
            let nul = input.replace('\n', "\0");
            for profile in ["balanced", "aggressive"] {
                for machine in [&json, &nul] {
                    let project = Project::new();
                    let raw = project.filter(Some(profile), "full", "rg", machine.as_bytes());
                    assert!(raw == machine.as_bytes());
                    assert_eq!(project.json(&["output", "list"]), serde_json::json!([]));
                    assert_eq!(project.json(&["gain", "--project"])["totals"]["runs"], 0);
                }
            }
        }
    }

    #[test]
    fn literal_marker_collisions_disable_the_entire_candidate() {
        for literal in ["@1", "@2=literal", "@001suffix", "@0 warning: ignored"] {
            let input = format!("{}src/last.rs:41:09:{literal}\n", lone_hits());
            for profile in ["balanced", "aggressive"] {
                assert!(
                    render(&input, profile) == input,
                    "{profile} collision with {literal}"
                );
            }
        }
    }

    #[test]
    fn repeated_diagnostics_remain_literal_even_beside_profitable_matches() {
        let evidence = [
            "warning: retry budget almost exhausted at queue.rs:33:4",
            "error: synthetic read failed at queue.rs:55:9",
            "HTTP 503 Service Unavailable from synthetic upstream",
            "SKIP 3 synthetic fixtures unavailable on this platform",
            "EXECUTED 12 integration scenarios for the synthetic project",
            "test result: FAILED. 7 passed; 1 failed; 2 ignored",
            "[command exited with code 43]",
            "api | 2026-12-27T12:00:17Z INFO request completed",
        ];
        for (index, detail) in evidence.iter().enumerate() {
            let diagnostic = (0..12)
                .map(|file| format!("src/report{file}.rs:71:03:{detail}\n"))
                .collect::<String>();
            let mixed = format!(
                "{}src/local.rs:4:{detail}\nsrc/other.rs:5:08:{detail}\n",
                lone_hits()
            );
            for profile in ["balanced", "aggressive"] {
                assert!(
                    render(&diagnostic, profile) == diagnostic,
                    "{profile} diagnostic {index}"
                );
                let display = render(&mixed, profile);
                assert_eq!(
                    display.matches(detail).count(),
                    2,
                    "{profile} diagnostic {index}"
                );
                assert!(display == mixed || restore(&display).as_deref() == Some(mixed.as_str()));
            }
        }
    }

    #[test]
    fn uncertain_or_unprofitable_inputs_have_no_reference_legend() {
        let too_short = "界".repeat(14);
        let unicode = format!("a.rs:1:{too_short}\nb.rs:1:{too_short}\nc.rs:1:{too_short}\n");
        let hypothetical = format!("{BODIES}\na.rs:1:@1={too_short}\nb.rs:1:@1\nc.rs:1:@1\n");
        assert!(hypothetical.len() < unicode.len());
        assert!(hypothetical.chars().count() > unicode.chars().count());
        let one_path = (1..=12)
            .map(|line| format!("src/single.rs:{line}:{FIRST}\n"))
            .collect::<String>();
        for profile in ["balanced", "aggressive"] {
            assert!(render(&unicode, profile) == unicode);
            assert!(!render(&one_path, profile).contains(BODIES));
            for invalid in [
                "--",
                "src/tail.rs-8-context",
                "14:bare hit",
                "rg: synthetic access denied",
            ] {
                let input = format!("{}{invalid}\n", lone_hits());
                let display = render(&input, profile);
                assert!(!display.contains(BODIES), "{profile} mixed syntax");
                assert!(display.ends_with(&format!("{invalid}\n")));
            }
        }
    }

    #[test]
    fn body_equality_is_byte_exact_across_whitespace_and_unicode_variants() {
        let mut unique = String::new();
        for (index, suffix) in ["é", "e\u{301}", "é ", "é  ", "É"].iter().enumerate() {
            writeln!(unique, "src/variant{index}.rs:7:02:{FIRST}{suffix}").unwrap();
        }
        let input = lone_hits() + &unique;
        for profile in ["balanced", "aggressive"] {
            let display = render(&input, profile);
            assert!(restore(&display).as_deref() == Some(input.as_str()));
            assert!(display.ends_with(&unique));
        }
    }
}

mod v5_rtk_parity {
    use super::{Project, compact_temp};
    use std::collections::BTreeSet;
    use std::fmt::Write;
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;
    use std::process::{Command, Output, Stdio};
    use std::sync::LazyLock;

    const JSON: &str = "keel compact --format json";

    // The 4.13 emitter always exits 43. Compile one configurable native child
    // for this corpus, then expose only its aliases on Keel's PATH.
    fn emitter() -> tempfile::TempDir {
        let tools = compact_temp::tempdir();
        fs::write(
            tools.path().join("emit.rs"),
            r#"
use std::{env, fs, io::{self, Write}};
fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.join("\n"), fs::read_to_string("args").unwrap());
    let mut calls = fs::OpenOptions::new().create(true).append(true).open("calls").unwrap();
    calls.write_all(b"1").unwrap();
    io::stdout().write_all(&fs::read("out").unwrap()).unwrap();
    io::stdout().flush().unwrap();
    io::stderr().write_all(&fs::read("err").unwrap()).unwrap();
    io::stderr().flush().unwrap();
    std::process::exit(env::var("BENCH_EXIT").unwrap().parse().unwrap());
}
"#,
        )
        .unwrap();
        let status = Command::new("rustc")
            .current_dir(tools.path())
            .args(["--edition", "2024", "emit.rs"])
            .status()
            .unwrap();
        assert!(status.success());
        tools
    }

    fn run(project: &Project, tools: &Path, command: &str, code: i32, raw: &str) -> Output {
        // Project::keel clears inherited settings. None exercises the default
        // profile, while full storage opts operations logs into local recovery.
        let mut keel = project.keel(None, "full");
        if command == JSON {
            let mut child = keel
                .args(["compact", "--format", "json"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut pipe = child.stdin.take().unwrap();
            return std::thread::scope(|scope| {
                scope.spawn(move || pipe.write_all(raw.as_bytes()).unwrap());
                child.wait_with_output().unwrap()
            });
        }

        // All fixture arguments are single words. Use bare command names so
        // spaces in the host temp directory cannot change hint dispatch.
        let mut words = command.split_ascii_whitespace();
        let tool = words.next().unwrap();
        let exe = |name: &str| {
            tools
                .join(name)
                .with_extension(std::env::consts::EXE_EXTENSION)
        };
        if !exe(tool).exists() {
            fs::copy(exe("emit"), exe(tool)).unwrap();
        }
        if tool == "mytool" {
            fs::create_dir_all(project.repo.join(".keel")).unwrap();
            fs::write(
                project.repo.join(".keel/compact.toml"),
                r#"
[[custom_filters]]
name = "migration audit"
match_command = "^mytool audit$"
strip_lines = ["^TRACE "]
"#,
            )
            .unwrap();
        }
        let (stdout, stderr) = match command {
            "git push origin main" | "cargo clippy" | "docker build ." => ("", raw),
            _ => (raw, ""),
        };
        let args = words.collect::<Vec<_>>();
        fs::write(project.repo.join("args"), args.join("\n")).unwrap();
        fs::write(project.repo.join("out"), stdout).unwrap();
        fs::write(project.repo.join("err"), stderr).unwrap();
        let result = keel
            .env("PATH", tools)
            .env("BENCH_EXIT", code.to_string())
            .args(["run", "--compact", "--", tool])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        project.once();
        result
    }

    fn recover(project: &Project, name: &str, raw: &str, stderr: &str) -> usize {
        static FOOTER: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(concat!(
                r"(?m)^\[keel: (?:[1-9][0-9]* lines omitted|output truncated|command failed)",
                r" \| full: keel output show ([0-9a-fA-F]{8})\]\r?\n\z",
            ))
            .unwrap()
        });
        let captures = FOOTER.captures(stderr).unwrap_or_else(|| {
            panic!(
                "{name}: missing or malformed footer {:?}",
                stderr.lines().last()
            )
        });
        assert_eq!(stderr.matches("[keel:").count(), 1, "{name}");
        let original = project.read(&["output", "show", &captures[1], "--full"]);
        assert!(
            original == raw.as_bytes(),
            "{name}: short ID recovered different bytes"
        );
        captures[0].len()
    }

    struct Bench {
        tools: tempfile::TempDir,
        programs: BTreeSet<&'static str>,
        table: String,
        input: usize,
        output: usize,
    }

    impl Bench {
        fn case(
            &mut self,
            command: &'static str,
            code: i32,
            raw: &str,
            floor: usize,
            keep: &[&str],
        ) -> String {
            let project = Project::new();
            let result = run(&project, self.tools.path(), command, code, raw);
            let name = if code == 0 {
                command.to_owned()
            } else {
                format!("{command} (exit {code})")
            };
            let stderr = String::from_utf8(result.stderr).unwrap();
            assert_eq!(result.status.code(), Some(code), "{name}: {stderr}");
            let footer_len = recover(&project, &name, raw, &stderr);
            if command != JSON {
                self.programs
                    .insert(command.split_ascii_whitespace().next().unwrap());
            }

            // Count every visible character, including stderr and the footer.
            let mut display = String::from_utf8(result.stdout).unwrap() + &stderr;
            let before = raw.chars().count();
            let after = display.chars().count();
            assert!(
                display.len() <= raw.len() && after <= before,
                "{name}: output grew"
            );
            assert!(
                (before - after) * 100 >= floor * before,
                "{name}: {before} -> {after} chars, below {floor}% reduction"
            );
            // The recovery hint must never satisfy a content assertion.
            display.truncate(display.len() - footer_len);
            assert!(!display.contains("[keel:"), "{name}: duplicate footer");
            for marker in keep {
                assert!(
                    display.contains(marker),
                    "{name}: lost {marker:?}\n{display}"
                );
            }
            self.input += before;
            self.output += after;
            writeln!(
                self.table,
                "| {name:<31} | {before:>11} | {after:>12} | {:>6.2}% |",
                saved(before, after)
            )
            .unwrap();
            display
        }
    }

    fn saved(before: usize, after: usize) -> f64 {
        (before - after) as f64 * 100.0 / before as f64
    }

    fn rows(count: usize, row: impl Fn(usize) -> String) -> String {
        (0..count).map(row).collect()
    }

    fn git(b: &mut Bench) {
        let status = format!(
            "On branch reconcile\nYour branch is ahead of 'origin/reconcile' by 2 commits.\n\
             Changes to be committed:\n{}\nUnmerged paths:\n\tboth modified:   src/router.rs\n\
             Changes not staged for commit:\n{}\nUntracked files:\n{}",
            rows(48, |i| format!(
                "\tnew file:   crates/api/src/routes/resource_{i}.rs\n"
            )),
            rows(96, |i| format!(
                "\tmodified:   crates/store/src/queries/account_{i}.rs\n"
            )),
            rows(36, |i| format!(
                "\ttests/fixtures/responses/account_{i}.json\n"
            )),
        );
        b.case(
            "git status",
            0,
            &status,
            85,
            &[
                "branch: reconcile (+2)",
                "staged (48)",
                "modified (96)",
                "untracked (36)",
                "conflicts (1): src/router.rs",
            ],
        );

        let mut patch = String::from(
            "diff --git a/Cargo.lock b/Cargo.lock\nindex 15f418c..1aa39d2 100644\n\
             --- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,240 +1,240 @@\n",
        );
        patch += &rows(60, |i| {
            format!(
                " [[package]]\n name = \"api-component-{i}\"\n-version = \"1.4.0\"\n+version = \"1.5.0\"\n source = \"registry+https://packages.example.invalid/index\"\n"
            )
        });
        for module in ["consumer", "producer", "scheduler"] {
            let path = format!("src/{module}.rs");
            writeln!(
                patch,
                "diff --git a/{path} b/{path}
index 163ad14..8fa12bc 100644
--- a/{path}
+++ b/{path}
@@ -41,7 +41,7 @@ fn dispatch() {{
     let mut job = queue.pop()?;
     job.mark_running();
     let key = job.key();
-    {module}.submit(key);
+    {module}.submit(key, job.deadline())?;
     metrics.sent.inc();
     job.commit();
     Ok(())"
            )
            .unwrap();
        }
        b.case(
            "git diff",
            0,
            &patch,
            80,
            &[
                "Cargo.lock: lockfile (+60 -60 omitted)",
                "-    consumer.submit(key);",
                "+    producer.submit(key, job.deadline())?;",
                "+    scheduler.submit(key, job.deadline())?;",
                "let key = job.key();",
            ],
        );

        let log = rows(64, |i| {
            format!(
                "commit {:08x}{i:032x}\nAuthor: Dev Team <dev@example.invalid>\nDate:   Thu Dec 31 12:{:02}:00 2026 +0000\n\n    route: migrate shard {i} to scoped leases\n\n    Release the lease after the write batch so the next reader can refresh the index.\n\n",
                0xc01a0000u32 + i as u32 * 256,
                59 - i % 60
            )
        });
        b.case(
            "git log",
            0,
            &log,
            80,
            &["c01a000 route: migrate shard 0", "(+39 older commits)"],
        );

        let mut progress = String::from("Enumerating objects: 320, done.\n");
        for phase in ["Counting", "Compressing", "Writing"] {
            progress += &rows(40, |i| {
                format!(
                    "{phase} objects: {:3}% ({}/320)\n",
                    (i + 1) * 100 / 40,
                    (i + 1) * 8
                )
            });
        }
        progress += "Total 320 (delta 185), reused 12 (delta 4)\nremote: Resolving deltas: 100% (185/185), done.\nTo example.invalid:team/service.git\n";
        b.case(
            "git push origin main",
            0,
            &format!("{progress}   7eab041..235dc9a  main -> main\n"),
            90,
            &[
                "To example.invalid:team/service.git",
                "7eab041..235dc9a  main -> main",
            ],
        );
        let rejected = " ! [remote rejected] main -> main (protected branch hook declined)\nerror: failed to push some refs to 'example.invalid:team/service.git'";
        b.case(
            "git push origin main",
            1,
            &format!("{progress}{rejected}\n"),
            90,
            &[rejected],
        );
    }

    fn search_and_files(b: &mut Bench) {
        let hits = rows(288, |i| {
            format!(
                "src/features/accounts/views/section_{:02}.tsx:{}:    const account = await loadAccount(session.userId, {{ region: regionId, includeArchived: false, trace: context.traceId, projection: fields[{}] }});\n",
                i / 9,
                20 + i % 9,
                i % 9
            )
        });
        b.case(
            "rg -n loadAccount src",
            0,
            &hits,
            80,
            &[
                "section_00.tsx\nL20: const account = await loadAccount",
                "(+3 more in file)",
                "more files omitted]",
            ],
        );

        let mut listing = String::from("total 1680\n");
        for dir in [".", "..", ".git", "node_modules", "target", "src"] {
            writeln!(listing, "drwxr-xr-x  12 dev staff  4096 Dec 30 09:12 {dir}").unwrap();
        }
        listing += &rows(144, |i| {
            format!(
                "-rw-r--r--   1 dev staff {:5} Dec 31 11:02 report-{i:03}.ts\n",
                1030 + i
            )
        });
        b.case(
            "ls -la",
            0,
            &listing,
            80,
            &[
                "src/",
                "report-000.ts",
                "node_modules/ (1 entries)",
                "more entries)",
            ],
        );

        let paths = rows(84, |i| {
            format!(
                "./src/services/shard_{i}.rs\n./target/debug/deps/libshard_{i}-{:016x}.rlib\n./node_modules/package-{i}/dist/index.js\n",
                0xada100 + i
            )
        });
        b.case(
            "find .",
            0,
            &paths,
            85,
            &[
                "shard_0.rs",
                "target/ (84 entries)",
                "node_modules/ (84 entries)",
            ],
        );

        let proof = "// FIXME: ERROR on expired leases must abort the transaction 界";
        let mut source = rows(60, |i| {
            format!("import {{ job{i} }} from './jobs/{i}';\r\n")
        });
        for i in 0..60 {
            writeln!(source, "export const route{i} = router.register('/api/v1/jobs/{i}', job{i}, {{ retries: 3, deadline: 1000 }});\r").unwrap();
            if i == 30 {
                writeln!(source, "{proof}\r").unwrap();
            } else {
                writeln!(source, "router.onComplete(route{i}, ctx => metrics.observe(ctx.duration, ctx.region, ctx.status));\r").unwrap();
            }
            writeln!(source, "router.onRetry(route{i}, ctx => queue.reschedule(ctx.jobId, ctx.attempt, ctx.nextRun));\r").unwrap();
        }
        source += &rows(60, |i| format!("registry.add(route{i});\r\n"));
        assert_eq!(source.lines().count(), 300);
        b.case(
            "cat src/routes.ts",
            0,
            &source,
            70,
            &["import { job0 }", proof, "registry.add(route59);"],
        );
    }

    fn build_and_lint(b: &mut Bench) {
        let tests = |offset| {
            rows(120, |i| {
                format!(
                    "test store::transactions::round_trip_batch_{} ... ok\n",
                    i + offset
                )
            })
        };
        let (first, second) = (tests(0), tests(120));
        let ok = "test result: ok. 240 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.36s";
        b.case(
            "cargo test",
            0,
            &format!("running 240 tests\n{first}{second}\n{ok}\n"),
            95,
            &[ok],
        );
        let panic = "thread 'store::rollback' panicked at src/store.rs:217:9:\nassertion `left == right` failed\n  left: 41\n right: 42";
        let failed =
            "test result: FAILED. 240 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out";
        let input = format!(
            "running 241 tests\n{first}EXECUTED PostgreSQL rollback\n\
             SKIP replica check (no replica)\n{second}test store::rollback ... FAILED\n\n\
             failures:\n\n---- store::rollback stdout ----\n{panic}\n\n\
             failures:\n    store::rollback\n\n{failed}\n"
        );
        b.case(
            "cargo test",
            101,
            &input,
            90,
            &[
                "EXECUTED PostgreSQL rollback",
                "SKIP replica check (no replica)",
                "test store::rollback ... FAILED",
                panic,
                "failures:\n    store::rollback",
                failed,
            ],
        );

        let mut clippy = rows(64, |i| {
            format!(
                "warning: redundant clone\n  --> src/handlers/resource_{i}.rs:28:19\n   |\n28 |     submit(payload.clone());\n   |                   ^^^^^^^^ help: remove this\n   = note: `clippy::redundant_clone` on by default\n"
            )
        });
        clippy += "warning: `gateway` (lib) generated 64 warnings\n";
        b.case(
            "cargo clippy",
            0,
            &clippy,
            90,
            &[
                "warning: redundant clone",
                "src/handlers/resource_0.rs:28:19",
                "(+62 similar)",
                "generated 64 warnings",
            ],
        );

        let vitest = rows(96, |i| {
            format!(" ✓ src/pages/account-{i}.test.ts (3 tests) {}ms\n", 12 + i)
        });
        let green = format!(
            " RUN  v3.2.1\n{vitest}\n Test Files  96 passed (96)\n      Tests  288 passed (288)\n"
        );
        b.case(
            "vitest run",
            0,
            &green,
            90,
            &["96 passed (96)", "288 passed (288)"],
        );
        let js_failure = " FAIL  src/queue.test.ts > Queue > retries a stale item\n\
                          AssertionError: expected 2 to be 3\n- Expected: 3\n+ Received: 2\n \
                          ❯ src/queue.test.ts:47:18\n    at drain (src/queue.ts:82:5)";
        let red = format!(
            "{vitest}{js_failure}\n    at runSuite (node_modules/vitest/runner.js:12:8)\n \
             Test Files  1 failed | 96 passed (97)\n      Tests  1 failed | 288 passed (289)\n"
        );
        b.case(
            "vitest run",
            1,
            &red,
            85,
            &[
                js_failure,
                "1 failed | 96 passed (97)",
                "1 failed | 288 passed (289)",
            ],
        );

        let mut types = rows(72, |i| {
            format!(
                "src/forms/field{i}.ts(18,9): error TS2322: Type 'string' is not assignable to type 'number'.\n"
            )
        });
        let distinct = "src/router.ts(31,8): error TS2304: Cannot find name 'JobQueue'.";
        writeln!(types, "{distinct}\nFound 73 errors in 73 files.").unwrap();
        b.case(
            "tsc --noEmit",
            2,
            &types,
            90,
            &[
                "field0.ts(18,9): error TS2322: Type 'string' is not assignable to type 'number'.",
                "(+70 similar)",
                distinct,
                "Found 73 errors in 73 files.",
            ],
        );

        let unused = "18:7  error  'id' is assigned a value but never used  @typescript-eslint/no-unused-vars";
        let console = "25:3  error  Unexpected console statement  no-console";
        let lint = rows(40, |i| {
            format!("\n/work/src/routes/view{i}.tsx\n  {unused}\n  {console}\n")
        }) + "\n✖ 80 problems (80 errors, 0 warnings)\n";
        let display = b.case(
            "eslint src",
            1,
            &lint,
            70,
            &[
                "/work/src/routes/view0.tsx",
                unused,
                console,
                "✖ 80 problems (80 errors, 0 warnings)",
            ],
        );
        assert_eq!(display.matches("(+38 similar)").count(), 2);

        let warning = "npm WARN deprecated transport@1.4.0: use transport@2 instead";
        let install = rows(120, |i| {
            format!(
                "npm http fetch GET 200 https://registry.example.invalid/package-{i} {}ms (cache miss)\n",
                83 + i
            )
        }) + warning
            + "\nnpm WARN peer dependency missing: react@18\nadded 120 packages, and audited 121 packages in 4s\nfound 0 vulnerabilities\n";
        b.case(
            "npm install",
            0,
            &install,
            95,
            &[
                warning,
                "npm WARN peer dependency missing: react@18",
                "installed 120 packages in 4s",
            ],
        );
    }

    fn other_toolchains(b: &mut Bench) {
        let pytest = rows(120, |i| {
            format!(
                "tests/test_accounts.py::test_round_trip[tenant-{i}] PASSED [{:3}%]\n",
                (i + 1) * 100 / 121
            )
        });
        let traceback = "Traceback (most recent call last):\n  File \"tests/test_accounts.py\", line 91, in test_balance\n    assert total == 42\nE   AssertionError: assert 41 == 42";
        let failure =
            "FAILED tests/test_accounts.py::test_balance - AssertionError: assert 41 == 42";
        let session = format!(
            "================ test session starts ================\ncollected 121 items\n\
             {pytest}tests/test_accounts.py::test_balance FAILED [100%]\n\
             ================ FAILURES ================\n{traceback}\n{failure}\n\
             ================ 1 failed, 120 passed in 0.84s ================\n"
        );
        b.case(
            "pytest -vv",
            1,
            &session,
            90,
            &[
                "test_balance FAILED [100%]",
                traceback,
                failure,
                "1 failed, 120 passed",
            ],
        );

        let mut go = String::new();
        for package in ["cache", "storage", "router", "queue", "leases"] {
            go += &rows(32, |i| {
                format!(
                    "=== RUN   TestRoundTrip/region_{i}\n--- PASS: TestRoundTrip/region_{i} (0.01s)\n"
                )
            });
            writeln!(go, "PASS\nok  \texample.invalid/core/{package}\t0.323s").unwrap();
        }
        let failed = "    commit_test.go:83: expected revision 12, got 11\n--- FAIL: TestCommit (0.02s)\nFAIL\nFAIL\texample.invalid/core/transactions\t0.021s\nFAIL";
        writeln!(go, "=== RUN   TestCommit\n{failed}").unwrap();
        b.case(
            "go test -v ./...",
            1,
            &go,
            90,
            &["ok  \texample.invalid/core/cache", failed],
        );

        let passed = rows(100, |i| {
            format!("  Passed Billing.Tests.LedgerTests.Reconcile(batch: {i}) [12 ms]\n")
        });
        let summary = "Passed!  - Failed: 0, Passed: 100, Skipped: 0, Total: 100, Duration: 1 s";
        b.case(
            "dotnet test",
            0,
            &format!("{passed}{summary}\n"),
            95,
            &[summary],
        );

        let objects = rows(80, |i| {
            format!(
                "[{:3}%] Building CXX object CMakeFiles/api.dir/src/route_{i}.cc.o\n",
                i + 1
            )
        });
        let diagnostic = "src/queue.cc:81:7: error: 'drain' was not declared in this scope";
        let make = "gmake: *** [Makefile:91: all] Error 2";
        b.case(
            "cmake --build build",
            2,
            &format!("{objects}{diagnostic}\n{make}\n"),
            90,
            &[diagnostic, make],
        );
    }

    fn operations(b: &mut Bench) {
        let mut build = String::from(
            "#1 [internal] load build definition from Dockerfile\n#1 transferring dockerfile: 2.41kB done\n#1 DONE 0.0s\n",
        );
        for (stage, name) in ["deps", "builder", "runtime"].iter().enumerate() {
            for layer in 1..=8 {
                let step = stage * 8 + layer + 1;
                writeln!(build, "#{step} [{name} {layer}/8] COPY packages/module-{step}/ ./packages/module-{step}/\n#{step} sha256:{step:064x} 1.42MB / 1.42MB done\n#{step} DONE 0.3s").unwrap();
            }
        }
        let step = "#26 [test 1/1] RUN npm run check";
        let failure = "#26 ERROR: process \"/bin/sh -c npm run check\" did not complete successfully: exit code: 2";
        writeln!(build, "{step}\n#26 0.310 src/app.ts(12,4): error TS2304: Cannot find name 'Router'.\n{failure}\nERROR: failed to solve: exit code: 2").unwrap();
        b.case(
            "docker build .",
            1,
            &build,
            85,
            &[
                step,
                "src/app.ts(12,4): error TS2304: Cannot find name 'Router'.",
                failure,
                "ERROR: failed to solve: exit code: 2",
            ],
        );

        let mut containers = String::from(
            "CONTAINER ID   IMAGE                    COMMAND          CREATED       STATUS          PORTS        NAMES\n",
        );
        containers += &rows(200, |i| {
            format!(
                "{:012x}   registry.local/api:5.0   \"./api serve\"    2 hours ago   Up 2 hours      8080/tcp     api-{i:03}\n",
                0xa3bc2007d100u64 + i as u64
            )
        });
        let exited = "11ab23cd45ef   registry.local/etl:4.1   \"./etl sync\"     2 hours ago   Exited (137) 12 minutes ago   etl-sync";
        writeln!(containers, "{exited}").unwrap();
        b.case(
            "docker ps -a",
            0,
            &containers,
            70,
            &["CONTAINER ID", "api-000", exited, "more rows)"],
        );

        let mut pods = String::from(
            "NAME                                  READY   STATUS             RESTARTS        AGE\n",
        );
        pods += &rows(200, |i| {
            format!(
                "api-worker-7647d85d56-{i:05}            1/1     Running            0               3d\n"
            )
        });
        let unhealthy =
            "billing-worker-68dfcc78c6-4sxha       0/1     CrashLoopBackOff   19 (32s ago)    34m";
        writeln!(pods, "{unhealthy}").unwrap();
        b.case(
            "kubectl get pods",
            0,
            &pods,
            75,
            &["api-worker-7647d85d56-00000", unhealthy, "more rows)"],
        );

        let requests = |minute| {
            rows(60, |i| {
                format!(
                    "2026-12-31T10:{minute}:{i:02}Z INFO request_id={minute}-{i} GET /healthz HTTP 200\n"
                )
            })
        };
        let http = "2026-12-31T10:17:59Z ERROR POST /invoice HTTP 500 Internal Server Error\n    at invoice (src/billing.ts:104:17)";
        let logs = format!("{}{http}\n{}", requests(17), requests(18));
        b.case(
            "kubectl logs billing",
            0,
            &logs,
            90,
            &["GET /healthz HTTP 200", "×60", http],
        );

        let mut pr = String::from(
            "title:\tUse scoped leases for queue consumers\nstate:\tOPEN\nauthor:\tdev\n--\n\
             ## Summary\nRelease the lease after commit so consumers can retry an interrupted batch.\n\n\
             ## Coverage bot\n| File | Coverage | Lines |\n| --- | --- | --- |\n",
        );
        pr += &rows(80, |i| {
            format!("| src/consumers/partition_{i}.ts | 98% | {} |\n", 100 + i)
        });
        pr += "<!-- coverage-bot: generated report -->\n![build](https://ci.example.invalid/badges/build.svg)\n";
        let review = "reviewer requested changes: ERROR releasing the lease before commit can duplicate a debit (src/worker.ts:94).";
        writeln!(pr, "## Review\n{review}").unwrap();
        let display = b.case(
            "gh pr view 418 --comments",
            0,
            &pr,
            80,
            &[
                "Use scoped leases for queue consumers",
                "## Summary",
                review,
            ],
        );
        assert!(!display.contains("coverage-bot") && !display.contains("badges/build"));
    }

    fn other(b: &mut Bench) {
        let items: Vec<_> = (0..200)
            .map(|i| {
                serde_json::json!({
                    "id": i, "worker": format!("quartz-{i}"), "region": "北区",
                    "result": if i == 103 { "FAILED shard import" } else { "committed" }
                })
            })
            .collect();
        let raw = serde_json::to_string_pretty(&items).unwrap();
        b.case(
            JSON,
            0,
            &raw,
            95,
            &[
                "[json: 200 items",
                "quartz-0",
                "quartz-103",
                "FAILED shard import",
                "quartz-199",
            ],
        );

        let noise = |start| {
            rows(100, |i| {
                format!(
                    "INFO syncing shard {} from the primary region into local cache\n",
                    start + i
                )
            })
        };
        let incident = "ERROR stale cursor for shard 101\n    at sync (scripts/sync.js:94:11)";
        let log = format!(
            "{}{}\n{}EXECUTED 200 checks\n",
            noise(0),
            incident,
            noise(100)
        );
        b.case(
            "node scripts/sync.js",
            1,
            &log,
            70,
            &[
                "INFO syncing shard 0 ",
                incident,
                "EXECUTED 200 checks",
                "lines omitted",
            ],
        );

        let audit = rows(90, |i| {
            format!("TRACE scanning migration {i:04} for stale schema references\n")
        });
        let proof = "TRACE ERROR migration 0042 references a missing column";
        let raw =
            format!("{audit}{proof}\nEXECUTED migration audit\nsummary: 90 migrations, 1 issue\n");
        let display = b.case(
            "mytool audit",
            1,
            &raw,
            90,
            &[
                proof,
                "EXECUTED migration audit",
                "summary: 90 migrations, 1 issue",
            ],
        );
        assert!(
            !display.contains("TRACE scanning"),
            "custom strip_lines was ignored"
        );
    }

    #[test]
    fn default_profile_compression_and_recovery() {
        let mut b = Bench {
            tools: emitter(),
            programs: BTreeSet::new(),
            table: String::from(
                "\n| Command                         | Input chars | Output chars |   Saved |\n\
                   |:--------------------------------|------------:|-------------:|--------:|\n",
            ),
            input: 0,
            output: 0,
        };
        git(&mut b);
        search_and_files(&mut b);
        build_and_lint(&mut b);
        other_toolchains(&mut b);
        operations(&mut b);
        other(&mut b);
        println!(
            "{}| {:<31} | {:>11} | {:>12} | {:>6.2}% |",
            b.table,
            "Weighted total",
            b.input,
            b.output,
            saved(b.input, b.output)
        );
        assert!(b.programs.len() >= 18, "only ran {:?}", b.programs);
        assert!((b.input - b.output) * 100 >= 80 * b.input);

        // Controls outside the compression corpus isolate the exit-status
        // trigger. All benchmark fixtures above also omit or clip some text.
        for code in [0, 1] {
            let project = Project::new();
            let raw = "index unchanged\n";
            let result = run(&project, b.tools.path(), "node check.js", code, raw);
            assert_eq!(result.status.code(), Some(code));
            assert_eq!(result.stdout, raw.as_bytes());
            if code == 0 {
                assert!(result.stderr.is_empty());
            } else {
                let stderr = String::from_utf8(result.stderr).unwrap();
                assert!(stderr.starts_with("[keel: command failed |"));
                recover(&project, "node check.js", raw, &stderr);
            }
        }
    }
}

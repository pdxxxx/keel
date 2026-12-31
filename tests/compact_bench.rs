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
            let alias = match profile {
                "safe" => Some(Some("unexpected-value")),
                "balanced" => Some(None),
                _ => None,
            };
            if let Some(alias) = alias {
                check(
                    case.display(&Project::new(), alias, tools.path()) == display,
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
        for profile in [Some("balanced"), None, Some("aggressive")] {
            let bytes = Project::new().filter(profile, "off", "rg", input.as_bytes());
            let display = String::from_utf8(bytes).unwrap();
            println!(
                "{}",
                serde_json::json!({
                    "suite": "rg_cross_file",
                    "layout": if paired { "paired" } else { "lone" },
                    "profile": profile.unwrap_or("default"),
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

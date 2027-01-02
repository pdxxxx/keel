//! Whole-output filters. The command hint selects a display format only.
//! It must never be used to authorize execution or to reconstruct argv.
mod build_test;
mod git;
pub(crate) mod numbered;
mod ops_generic;
mod powershell;
mod search_fs;

use super::{Family, config::CompactConfig};
use regex::Regex;
use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterOutcome {
    pub display: String,
    pub omitted_lines: usize,
    pub truncated: bool,
    pub applied: bool,
}

impl FilterOutcome {
    fn unchanged(raw: &str) -> Self {
        Self {
            display: raw.to_owned(),
            omitted_lines: 0,
            truncated: false,
            applied: false,
        }
    }
}

/// Count suppressed source lines directly. Generated headers and omission
/// markers aren't evidence that any of those source lines survived.
#[derive(Default)]
struct Output {
    lines: Vec<String>,
    omitted: usize,
    clipped: bool,
}

impl Output {
    fn push(&mut self, text: impl Into<String>) {
        self.lines.push(text.into());
    }

    fn line(&mut self, line: &str, width: usize) {
        if is_proof_or_critical(line) {
            self.push(line);
        } else {
            let clipped = truncate_line(line, width);
            self.clipped |= matches!(clipped, Cow::Owned(_));
            self.push(clipped);
        }
    }

    fn window(&mut self, head: usize, tail: usize) {
        let end = self.lines.len().saturating_sub(tail);
        if head >= end {
            return;
        }
        let mut skipped = 0;
        let mut result = Vec::new();
        for (i, line) in self.lines.drain(..).enumerate() {
            if (head..end).contains(&i)
                && !is_proof_or_critical(&line)
                && !line.ends_with(" similar)")
            {
                skipped += 1;
                self.omitted += 1;
            } else {
                if skipped > 0 {
                    result.push(format!("[... {skipped} lines omitted ...]"));
                    skipped = 0;
                }
                result.push(line);
            }
        }
        if skipped > 0 {
            result.push(format!("[... {skipped} lines omitted ...]"));
        }
        self.lines = result;
    }

    fn cluster(&mut self) {
        if self.lines.len() < 3 {
            return;
        }
        let clustered = cluster_diagnostics(&self.lines);
        let retained = clustered
            .iter()
            .filter(|l| !(l.starts_with("  (+") && l.ends_with(" similar)")))
            .map(|l| l.lines().count())
            .sum::<usize>();
        self.omitted += self
            .lines
            .iter()
            .map(|l| l.lines().count())
            .sum::<usize>()
            .saturating_sub(retained);
        self.lines = clustered;
    }
}

pub(super) fn pipeline(
    family: Family,
    hint: &'static str,
    raw: &str,
    config: &CompactConfig,
) -> FilterOutcome {
    // A literal file may contain CRs or escape sequences. Treat neither as
    // progress frames, and preserve the line endings of Windows pipelines.
    // Out-String wraps the single value from Get-Content -Raw in Windows
    // line endings even for LF-only source. Keep that framing separate.
    let text = if hint == "get-content"
        && let Some(body) = raw.strip_suffix("\r\n\r\n")
        && body.contains('\n')
        && !body.contains('\r')
    {
        body
    } else {
        raw
    };
    let crlf = text.contains("\r\n");
    if text.split_inclusive('\n').any(|row| {
        let body = row.strip_suffix("\r\n").unwrap_or(row);
        body.contains('\r') || crlf && body.ends_with('\n')
    }) || family != Family::OpsTable
        && (raw.contains('\x1b') || raw.lines().any(powershell::diagnostic))
    {
        return FilterOutcome::unchanged(raw);
    }
    let mut result = compress(family, Some(hint), text, None, config);
    if text.len() != raw.len() {
        result.display.push_str(&raw[text.len()..]);
    }
    if crlf && result.applied {
        result.display = result.display.replace('\n', "\r\n");
        if result.display.len() >= raw.len()
            || result.display.chars().count() >= raw.chars().count()
        {
            return FilterOutcome::unchanged(raw);
        }
    }
    result
}

pub fn compress(
    family: Family,
    command_hint: Option<&str>,
    raw: &str,
    exit_code: Option<i32>,
    config: &CompactConfig,
) -> FilterOutcome {
    let unchanged = || FilterOutcome::unchanged(raw);
    let hint = command_hint.unwrap_or_default().trim();
    if raw.is_empty() || raw.contains('\0') {
        return unchanged();
    }

    // Avoid copying the complete input twice in the common plain-text case.
    let mut clean = Cow::Borrowed(raw);
    if raw.contains(['\x1b', '\u{009b}', '\u{009d}']) {
        clean = Cow::Owned(strip_ansi(raw));
    }
    if clean.contains('\r') {
        clean = Cow::Owned(collapse_carriage_returns(&clean));
    }
    // Use the structured sampler for small JSON documents and reject ambiguous
    // keys before generic line filtering could change a machine record.
    let output = if family == Family::Json {
        if clean.chars().nth(1500).is_none() {
            let Some(display) = crate::compact::formats::summarize_json(&clean) else {
                return unchanged();
            };
            Output {
                lines: display.lines().map(String::from).collect(),
                clipped: true,
                ..Default::default()
            }
        } else {
            let Some(output) = ops_generic::json(&clean, config) else {
                return unchanged();
            };
            output
        }
    } else {
        dispatch(family, hint, &clean, exit_code, config)
    };
    let mut display = output.lines.join("\n");
    if clean.ends_with('\n') && !display.is_empty() {
        display.push('\n');
    }
    if display.is_empty()
        || raw.contains("\r\n") && display == clean
        || display.len() >= raw.len()
        || display.chars().count() >= raw.chars().count()
    {
        return unchanged();
    }
    FilterOutcome {
        display,
        omitted_lines: output.omitted,
        truncated: output.clipped || output.omitted > 0,
        applied: true,
    }
}

fn dispatch(
    family: Family,
    hint: &str,
    text: &str,
    code: Option<i32>,
    c: &CompactConfig,
) -> Output {
    let lower = hint.to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    let program = words
        .next()
        .unwrap_or_default()
        .trim_matches(['\'', '"'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd");
    let args: Vec<_> = words.collect();
    match program {
        "numbered-source" => return numbered::source(text, c),
        "select-string" if family == Family::Log => return powershell::matches(text, c),
        "format-table" if matches!(family, Family::OpsTable | Family::Log) => {
            return powershell::table(text);
        }
        "git" => {
            let mut words = args.iter().copied();
            while let Some(word) = words.next() {
                match word {
                    "-c" | "--git-dir" | "--work-tree" => {
                        words.next();
                    }
                    _ if word.starts_with('-') => continue,
                    "status" => return git::status(text, c),
                    "show" | "diff" => return git::diff(text, c),
                    "log" => return git::log(text, c),
                    "grep" => return search_fs::search(text, c),
                    "ls-files" | "ls-tree" => return search_fs::list(text, c),
                    "push" | "pull" | "fetch" | "commit" | "add" | "branch" | "stash"
                    | "worktree" => return git::action(text, code, c),
                    _ => break,
                }
            }
        }
        "rg" if args.contains(&"--files") => return search_fs::list(text, c),
        "rg" | "grep" | "egrep" | "fgrep" | "select-string" | "sls" | "ast-grep" => {
            return search_fs::search(text, c);
        }
        "ls" | "dir" | "get-childitem" | "gci" | "tree" | "find" | "fd" | "fdfind" | "eza"
        | "exa" => {
            return search_fs::list(text, c);
        }
        "cat" | "bat" | "batcat" | "head" | "tail" | "get-content" | "gc" => {
            return search_fs::read(text, c);
        }
        "docker" | "docker-compose" | "podman" | "oc" | "systemctl" | "kubectl" | "helm"
        | "journalctl" | "gh" | "glab" => {
            return ops_generic::ops(program, &args, text, code, c);
        }
        "rspec" | "phpunit" | "pest" | "deno" | "swift" | "sbt" | "mvnw" | "mvnd"
        | "golangci-lint" | "rubocop" | "bunx" | "cargo" | "rustc" | "rustfmt" | "npm" | "pnpm"
        | "yarn" | "bun" | "npx" | "vitest" | "jest" | "mocha" | "playwright" | "tsc"
        | "eslint" | "biome" | "prettier" | "vite" | "next" | "pytest" | "py.test" | "unittest"
        | "ruff" | "mypy" | "pip" | "pip3" | "uv" | "go" | "dotnet" | "mvn" | "gradle"
        | "gradlew" | "cmake" | "ninja" | "ctest" | "make" | "g++" | "clang" | "gcc" => {
            return build_test::build(family, text, code, c);
        }
        "node" | "python" | "python3"
            if args.iter().any(|arg| {
                matches!(
                    *arg,
                    "--test" | "unittest" | "pytest" | "pip" | "mypy" | "ruff"
                ) || arg.contains("vitest")
                    || arg.contains("jest")
            }) =>
        {
            return build_test::build(family, text, code, c);
        }
        _ => {}
    }
    match family {
        Family::GitStatus => git::status(text, c),
        Family::GitDiff => git::diff(text, c),
        Family::GitLog if text.lines().any(|l| l.starts_with("diff --git ")) => git::diff(text, c),
        Family::GitLog => git::log(text, c),
        Family::Rg => search_fs::search(text, c),
        Family::CargoTest
        | Family::CargoBuild
        | Family::Pytest
        | Family::NodeTest
        | Family::Developer => build_test::build(family, text, code, c),
        Family::OpsTable => ops_generic::table(text, c),
        Family::OpsLog | Family::Generic | Family::Log | Family::Json => {
            ops_generic::generic(text, c)
        }
    }
}

pub fn strip_ansi(text: &str) -> String {
    // CSI (including SGR), OSC with BEL or ST terminators, and short escapes.
    static ANSI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:\x1b\[|\u{009b})[0-?]*[ -/]*[@-~]",
            r"|(?:\x1b\]|\u{009d})[^\x07\x1b\u{009c}\r\n]*(?:\x07|\x1b\\|\u{009c})",
            r"|\x1b[=>78DEHM]"
        ))
        .unwrap()
    });
    ANSI.replace_all(text, "").into_owned()
}

pub fn collapse_carriage_returns(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for row in text.split_inclusive('\n') {
        let line = row.strip_suffix('\n').unwrap_or(row);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut frames = line.split('\r').peekable();
        while let Some(frame) = frames.next() {
            if frames.peek().is_none() {
                out.push_str(frame);
            } else if is_proof_or_critical(frame) {
                out.push_str(frame);
                out.push('\n');
            }
        }
        if row.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub fn truncate_line(line: &str, max_chars: usize) -> Cow<'_, str> {
    if line.len() <= max_chars || line.chars().nth(max_chars).is_none() {
        return Cow::Borrowed(line);
    }
    let mut short: String = line.chars().take(max_chars.saturating_sub(3)).collect();
    short.push_str(&"..."[..max_chars.min(3)]);
    Cow::Owned(short)
}

fn proof(line: &str) -> bool {
    static PROOF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\b(?:skip(?:ped)?|executed|timed out|cancelled|truncated)\b").unwrap()
    });
    PROOF.is_match(line)
}

pub fn is_proof_or_critical(line: &str) -> bool {
    static CRITICAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?i-u)\b(?:err|errors?|warn(?:ings?)?|fail(?:ed|ures?)?|panic(?:ked)?|fatal|critical|",
        r"traceback|assert(?:ion(?:error)?)?|segfault|segmentation fault|exception|",
        r"[a-z]+(?:error|exception)|conflict|rejected|denied|unavailable|timeout|",
        r"crashloopbackoff|imagepullbackoff|errimagepull|oomkilled|evicted|unhealthy|",
        r"degraded|pending|restarting|notready|exited|blocked|unauthorized|forbidden)\b",
        r#"|(?:^|[ \t="'/:])5[0-9]{2}(?:[ \t,"]|$)"#,
        r#"|^[ \t]*(?:not ok |--> |[Ee]   |at |File ")"#,
    )).unwrap()
    });
    proof(line)
        || CRITICAL.is_match(line)
        || line.trim_start().starts_with(['✗', '✖', '×'])
        || ["错误", "失败", "警告", "跳过", "异常"]
            .iter()
            .any(|w| line.contains(w))
}

fn diagnostic_key(line: &str) -> Option<String> {
    static FAILURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i-u)\b(?:fail(?:ed|ures?)?|panic(?:ked)?|fatal|assertionerror|traceback|segfault)\b"
    ).unwrap()
    });
    if proof(line) || FAILURE.is_match(line) {
        return None;
    }
    let line = line.lines().next()?;
    static DIAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\b(?:errors?|warn(?:ing)?|ts[0-9]{4,5}|[efw][0-9]{3}|[a-z]+(?:error|exception))\b")
            .unwrap()
    });
    if !DIAG.is_match(line) {
        return None;
    }
    // Keep the actual code and message. Different errors at one location
    // must not merge just because the compiler gave them the same code.
    static LOCATION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^.*?(?:\([0-9]+,[0-9]+\)|:[0-9]+(?::[0-9]+)?)(?::| -)[ \t]*|^[ \t]*[0-9]+:[0-9]+[ \t]+",
        )
        .unwrap()
    });
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)0x[0-9a-f]+|\b(id|pid|request|worker|task|line|port)(?:[ =:#]+)[0-9]+\b")
            .unwrap()
    });
    let message = LOCATION.replace(line, "");
    Some(VARIABLE.replace_all(&message, "$1#").into_owned())
}

pub fn cluster_diagnostics(lines: &[String]) -> Vec<String> {
    let mut groups = HashMap::<String, (usize, usize)>::new();
    let mut result = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(key) = diagnostic_key(line) {
            let (count, slot) = groups.entry(key).or_default();
            *count += 1;
            if *count > 2 {
                if *count == 3 {
                    *slot = result.len();
                    result.push(String::new());
                }
                result[*slot] = format!("  (+{} similar)", *count - 2);
                continue;
            }
        }
        result.push(line.clone());
    }
    result
}

#[cfg(test)]
fn fixture(
    family: Family,
    command: &str,
    raw: &str,
    code: i32,
    minimum: usize,
    required: &[&str],
) -> String {
    let result = compress(
        family,
        Some(command),
        raw,
        Some(code),
        &CompactConfig::default(),
    );
    measure(command, raw, &result, minimum, required);
    result.display
}

#[cfg(test)]
fn measure(label: &str, raw: &str, result: &FilterOutcome, minimum: usize, required: &[&str]) {
    let input = raw.chars().count();
    let output = result.display.chars().count();
    let ratio = 100. * (input - output) as f64 / input as f64;
    println!("fixture {label} | {input} -> {output} chars | {ratio:.2}%");
    assert!(
        result.applied && result.display.len() < raw.len() && ratio >= minimum as f64,
        "{label}: {ratio:.2}% reduction, expected {minimum}% or more. {:.500}",
        result.display
    );
    for signal in required {
        assert!(
            result.display.contains(signal),
            "{label}: lost {signal:?} in {:.800}",
            result.display
        );
    }
    for signal in ["SKIP", "EXECUTED"] {
        assert_eq!(
            result.display.matches(signal).count(),
            raw.matches(signal).count(),
            "{label}: {signal}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_controls_carriage_returns_and_unicode_boundaries() {
        let input = "\x1b[2K\x1b[32mgreen\x1b[0m\x1b]8;;https://example.org\x1b\\link\x1b]8;;\x07";
        assert_eq!(strip_ansi(input), "greenlink");
        assert_eq!(
            collapse_carriage_returns(
                "Downloading 1% \rDownloading 2% \rDone\r\nSKIP db\r42%\rEXECUTED cache\rDone\r"
            ),
            "Done\nSKIP db\nEXECUTED cache\nDone"
        );
        assert_eq!(truncate_line("🦀中文abcdef", 5), "🦀中...");
        assert_eq!(truncate_line("abcdef", 1), ".");
        assert_eq!(truncate_line("abcdef", 0), "");
        assert!(matches!(truncate_line("中文", 2), Cow::Borrowed(_)));
    }

    #[test]
    fn noop_never_reports_false_savings() {
        let c = CompactConfig::default();
        for (family, raw) in [
            (Family::Generic, "abc\n"),
            (Family::GitStatus, " M file\n"),
            (Family::Rg, "x:1:a"),
            (Family::Log, "a\0b\n".repeat(90).as_str()),
        ] {
            assert_eq!(
                compress(family, None, raw, Some(1), &c),
                FilterOutcome {
                    display: raw.to_owned(),
                    applied: false,
                    truncated: false,
                    omitted_lines: 0
                }
            );
        }
    }

    #[test]
    fn signatures_keep_distinct_failures_proofs_and_first_two_examples() {
        let mut lines: Vec<_> = (0..30)
            .map(|i| format!("src/f{i}.ts:{i}:2: error TS2322: bad id {i} at 0xabc{i}"))
            .collect();
        lines.push("src/f4.ts:4:1: error TS2322: different reason".into());
        lines.extend(vec!["EXECUTED error path".to_owned(); 5]);
        let result = cluster_diagnostics(&lines);
        assert_eq!(result.len(), 9);
        assert_eq!(result[0..2], lines[0..2]);
        assert_eq!(result[2], "  (+28 similar)");
        assert_eq!(result[3..], lines[30..]);
    }

    #[test]
    fn tight_budgets_keep_critical_output_visible() {
        let c = CompactConfig {
            max_line_chars: 5,
            max_diff_lines: 0,
            max_log_entries: 0,
            max_rg_total: 0,
            max_fs_entries: 0,
            max_generic_lines: 0,
            ..Default::default()
        };
        let signals = [
            "SKIP database",
            "EXECUTED integration",
            "error[E0425]: long message",
            "FAILED test_unique",
            "panic: deadlock",
            "Traceback (most recent call last):",
            "AssertionError: bad operand",
            "fatal: bad object",
            "segfault in test",
            "WARN missing key",
            "HTTP/2 502 bad gateway",
        ];
        let raw = format!(
            "{}{}\n{}",
            "ordinary line\n".repeat(120),
            signals.join("\n"),
            "ordinary line\n".repeat(120)
        );
        for cmd in [
            "cat",
            "find",
            "rg",
            "cargo test",
            "git log",
            "git push",
            "git diff",
            "git status",
            "kubectl get",
            "npm test",
            "docker build",
            "gh pr view",
            "journalctl",
            "unknown",
        ] {
            let result = compress(Family::Generic, Some(cmd), &raw, Some(4), &c);
            for s in signals {
                assert!(result.display.contains(s), "{cmd}: {s}");
            }
        }
    }
}

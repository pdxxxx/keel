//! A suffix is safe only when the *entire* input is a literal display pipeline.
//! The host runs all the original stages. Never build a command from their argv.

use super::{RewriteOutcome, Rule, Script, Segment, basename, machine_output};
use crate::compact::{Family, developer, operations};

#[path = "powershell.rs"]
pub(super) mod powershell;
#[path = "tools.rs"]
mod tools;

const RENDER: &str = "Out-String -Stream";

/// Compare the lexical view with the original spelling. Shells disagree on
/// escaping, expansions, quote concatenation and Unicode quotation marks.
fn literal(raw: &str, text: &str, program: bool) -> bool {
    if text.is_empty()
        || raw.contains([
            '‘', '’', '‚', '‛', '“', '”', '„', '‟', '–', '—', '―', '\u{0085}', '\u{2028}',
            '\u{2029}',
        ])
    {
        return false;
    }
    if raw == text {
        return !text.starts_with(['@', '*', '?'])
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || r"-_./:\,*?+=~^".contains(c));
    }
    if program {
        return false;
    }
    for quote in ['\'', '"'] {
        if raw.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) == Some(text)
            && !text.contains(quote)
        {
            return quote == '\'' || !text.strip_suffix('$').unwrap_or(text).contains(['$', '`']);
        }
    }
    false
}

fn stage<'a>(command: &'a str, segment: &'a Segment, end: usize) -> Option<Vec<&'a str>> {
    let words = &segment.words;
    if !(1..=128).contains(&words.len()) {
        return None;
    }
    if powershell::names(&words[0].text).is_some() {
        let start = words[0].start;
        let raw = command.get(start..end)?.trim_end_matches([' ', '\t']);
        return powershell::stage(&words[0].text, raw);
    }
    for (i, word) in words.iter().enumerate() {
        let end = words.get(i + 1).map_or(end, |next| next.start);
        let raw = command.get(word.start..end)?.trim_end_matches([' ', '\t']);
        // A glob in a consumer could expand into extra input filenames.
        if !literal(raw, &word.text, i == 0)
            || (segment.piped && raw == word.text && raw.contains(['*', '?']))
            || (matches!(words[0].text.as_str(), "gh" | "gh.exe")
                && word.text.contains('?')
                && (raw == word.text || !word.text.contains("?ref=")))
        {
            return None;
        }
    }
    Some(words.iter().map(|w| w.text.as_str()).collect())
}

pub(super) fn github_command(command: &str, segment: &Segment, args: &[&str]) -> bool {
    // A shell glob can change the actual request. Validate API arguments
    // before losing the spelling of a quoted ref. Human formatting and
    // general non-API commands retain their existing wrapper behavior.
    if args.iter().any(|arg| {
        matches!(
            arg.split('=').next(),
            Some("--jq" | "-q" | "--template" | "-t")
        )
    }) {
        return false;
    }
    if !args.iter().any(|arg| arg.contains('?') || *arg == "api") {
        return true;
    }
    stage(command, segment, segment.end).is_some_and(|words| {
        matches!(words[0], "gh" | "gh.exe")
            && operations::github_display(&words[1..]) == Some(Family::OpsLog)
    })
}

fn number(value: &str) -> bool {
    value.bytes().all(|c| c.is_ascii_digit()) && value.parse::<u16>().is_ok_and(|n| n <= 10_000)
}

fn limit(value: &str) -> bool {
    number(value) && value.parse::<u16>().is_ok_and(|n| n > 0)
}

fn lines(args: &[&str]) -> bool {
    match args {
        [] => true,
        ["-n" | "--lines", n] => limit(n),
        [arg] => arg
            .strip_prefix("-n")
            .or_else(|| arg.strip_prefix("--lines="))
            .or_else(|| arg.strip_prefix('-'))
            .is_some_and(limit),
        _ => false,
    }
}

fn file(path: &str) -> bool {
    let path = path.to_ascii_lowercase().replace('\\', "/");
    let relative = match path.as_bytes() {
        [drive, b':', b'/', ..] if drive.is_ascii_alphabetic() => &path[3..],
        _ => &path,
    };
    !relative.is_empty()
        && !relative.starts_with('-')
        && !relative.contains([':', ',', '*', '?'])
        && !["/dev/", "/proc/", "/sys/", "//"]
            .iter()
            .any(|prefix| relative.starts_with(prefix))
        && !matches!(
            relative.rsplit('.').next(),
            Some(
                "json"
                    | "jsonl"
                    | "ndjson"
                    | "xml"
                    | "yaml"
                    | "yml"
                    | "csv"
                    | "tsv"
                    | "bin"
                    | "exe"
                    | "dll"
                    | "zip"
                    | "gz"
                    | "pdf"
                    | "png"
                    | "jpg"
                    | "db"
                    | "sqlite"
            )
        )
}

fn ripgrep(args: &[&str]) -> Option<&'static str> {
    match developer::ripgrep(args, developer::SearchInput::Pipeline)? {
        developer::SearchOutput::Matches => Some("rg"),
        developer::SearchOutput::Files => Some("file-list"),
    }
}

fn native(words: &[&str], out_string_only: bool) -> Option<&'static str> {
    let (program, args) = words.split_first()?;
    let name = program.strip_suffix(".exe").unwrap_or(program);
    let mut normalized = words.to_vec();
    normalized[0] = name;
    match name {
        "rg" => ripgrep(args),
        "git" => {
            let input = developer::SearchInput::Pipeline;
            let git = developer::git_command(args)?;
            if git.command == "ls-files" && git.valid_dirs(input) {
                return developer::options(git.args,
                    "--others --exclude-standard --cached --modified --deleted --deduplicate --full-name -o -c -m -d --",
                    &[], developer::path).then_some("file-list");
            }
            let end = words.iter().position(|s| *s == "--").unwrap_or(words.len());
            // Only the explicit final rendering of a simple numstat is a
            // display. Don't infer that a row count or another pipe is one.
            if out_string_only && normalized[..end] == ["git", "diff", "--numstat"] {
                return Some("git-diff");
            }
            match developer::git(git, input)? {
                Family::GitDiff => Some("git-diff"),
                Family::GitLog => Some("git-log"),
                Family::GitStatus => Some("git-status"),
                Family::Rg => Some("rg"),
                _ => None,
            }
        }
        "grep" if developer::family(&normalized) == Some(Family::Rg) => Some("rg"),
        "cat"
            if (!cfg!(windows) || *program == "cat.exe")
                && !args.is_empty()
                && args.iter().all(|path| file(path)) =>
        {
            Some("file-read")
        }
        "head" | "tail" => {
            let (path, options) = args.split_last()?;
            (lines(options) && file(path)).then_some("file-read")
        }
        "ls" if !cfg!(windows)
            && developer::options(args, "-a -l -la -al -lh -lah -alh -1", &[], developer::path) =>
        {
            Some("file-list")
        }
        "ps" | "tasklist" | "docker" | "podman" | "kubectl" | "oc"
            if operations::family(&normalized) == Some(Family::OpsTable) =>
        {
            Some("ops-table")
        }
        _ => tools::format(&normalized),
    }
}

fn classify(stages: &[Vec<&str>], merged: bool) -> Option<(&'static str, bool, bool)> {
    use powershell::Shape;
    let (first, rest) = stages.split_first()?;
    let out_string_only = matches!(rest, [last] if last[0].eq_ignore_ascii_case("out-string"));
    let (mut shape, mut format, mut ps) = if powershell::names(first[0]).is_some() {
        let (shape, format) = powershell::source(first, out_string_only)?;
        (shape, format, true)
    } else if !rest.is_empty() {
        (Shape::Text, native(first, out_string_only)?, false)
    } else {
        return None;
    };
    if merged
        && (ps
            || !matches!(
                format,
                "developer" | "cargo-test" | "cargo-build" | "node-test" | "pytest"
            ))
    {
        return None;
    }
    for (index, stage) in rest.iter().enumerate() {
        match stage.as_slice() {
            // A native suffix would hide rg's no-match status. Require a
            // final PowerShell consumer, validated by Shape::next below.
            ["rg" | "rg.exe", args @ ..]
                if index == 0
                    && powershell::names(rest.last()?[0]).is_some()
                    && matches!(first[0], "rg" | "rg.exe")
                    && format == "file-list"
                    && first.contains(&"--files")
                    && matches!(args, [pattern] | ["-i" | "-F", pattern] if !pattern.starts_with('-')) =>
                {}
            // A second rg may only keep or discard complete numbered lines
            // from stdin. Never accept a path, a second numbering, or a
            // transformation such as --only-matching here.
            ["rg" | "rg.exe", "-i", pattern]
                if index == 0
                    && rest.len() == 2
                    && powershell::canonical(rest[1][0]) == Some("select-object")
                    && format == "rg"
                    && matches!(
                        first.as_slice(),
                        ["rg" | "rg.exe", "-n" | "--line-number", ..]
                    )
                    && !pattern.starts_with('-') => {}
            ["head" | "tail" | "head.exe" | "tail.exe", args @ ..]
                if shape == Shape::Text && lines(args) => {}
            ["cat.exe"] if shape == Shape::Text => {}
            ["cat"] if shape == Shape::Text && !cfg!(windows) => {}
            _ => {
                // A bare Unix sort is a different program. Only resolve this
                // alias with PowerShell syntax elsewhere in the pipeline.
                if !ps
                    && stage[0].eq_ignore_ascii_case("sort")
                    && !stage[1..].iter().any(|arg| {
                        arg.eq_ignore_ascii_case("-unique")
                            || arg.eq_ignore_ascii_case("-descending")
                    })
                    && !rest[index + 1..].iter().any(|s| {
                        powershell::names(s[0]).is_some() && !s[0].eq_ignore_ascii_case("sort")
                    })
                {
                    return None;
                }
                shape = shape.next(stage)?;
                if shape == Shape::FileNames {
                    shape = Shape::Text;
                    format = "file-list";
                }
                // Remote source must retain the operations storage policy
                // even after a text search.
                if shape == Shape::Matches && format != "gh-source" {
                    if !matches!(
                        format,
                        "file-read" | "file-list" | "file-table" | "rg" | "select-string"
                    ) {
                        return None;
                    }
                    format = "select-string";
                }
                ps = true;
            }
        }
    }
    if shape == Shape::Cim || merged && !ps {
        return None;
    }
    Some((format, ps, shape.needs_render()))
}

pub(super) fn rewrite(
    command: &str,
    script: &Script,
    rules: &[Rule<'_>],
    extra: &[String],
) -> RewriteOutcome {
    use RewriteOutcome::*;
    let segments = &script.segments;
    if script.redirected && script.stderr_merge.is_none()
        || command.len() > 16 * 1024
        || segments.len() > 8
        || segments.iter().skip(1).any(|s| !s.piped)
    {
        return Passthrough;
    }
    let denied = |s: &str| rules.iter().any(|rule| rule.matches(s));
    let excluded = |name: &str| {
        extra
            .iter()
            .any(|item| basename(item).eq_ignore_ascii_case(name))
    };
    let mut stages = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        let mut end = segment.end;
        if i == 0
            && let Some(at) = script.stderr_merge
        {
            if !segment.producer
                || segment.skip
                || command
                    .get(at..end)
                    .map(|s| s.trim_end_matches([' ', '\t']))
                    != Some("2>&1")
            {
                return Passthrough;
            }
            end = at;
        }
        let Some(words) = stage(command, segment, end) else {
            return Passthrough;
        };
        if excluded(&basename(words[0]))
            || powershell::names(words[0]).is_some_and(|names| names.iter().any(|n| excluded(n)))
            || machine_output(&words[1..])
        {
            return Passthrough;
        }
        stages.push(words);
    }
    let Some((format, ps, render)) = classify(&stages, script.redirected) else {
        return Passthrough;
    };
    if excluded("keel") || render && excluded("out-string") {
        return Passthrough;
    }
    let filter = format!("keel compact --format {format}");
    let suffix = if ps {
        powershell::filter(&filter)
    } else {
        filter.clone()
    };
    let proposal = if render {
        format!("{command} | {RENDER} | {suffix}")
    } else {
        format!("{command} | {suffix}")
    };
    if denied(&filter) || render && denied(RENDER) || denied(&suffix) || denied(proposal.trim()) {
        return Denied;
    }
    if ps && !rules.is_empty() {
        match powershell::pipeline_denied(command, &proposal[command.len()..], segments, denied) {
            Some(true) => return Denied,
            None => return Passthrough,
            Some(false) => {}
        }
    }
    Rewritten(proposal)
}

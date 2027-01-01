//! A suffix is safe only when the *entire* input is a literal display pipeline.
//! The host runs all the original stages. Never build a command from their argv.

use super::{RewriteOutcome, Rule, Script, Segment, basename, machine_output};
use crate::compact::{Family, developer, operations};

#[path = "powershell.rs"]
mod powershell;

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

fn stage<'a>(command: &str, segment: &'a Segment) -> Option<Vec<&'a str>> {
    let words = &segment.words;
    if !(1..=128).contains(&words.len()) {
        return None;
    }
    for (i, word) in words.iter().enumerate() {
        let end = words.get(i + 1).map_or(segment.end, |next| next.start);
        let raw = command.get(word.start..end)?.trim_end_matches([' ', '\t']);
        // A glob in a consumer could expand into extra input filenames.
        if !literal(raw, &word.text, i == 0)
            || (segment.piped && raw == word.text && raw.contains(['*', '?']))
        {
            return None;
        }
    }
    Some(words.iter().map(|w| w.text.as_str()).collect())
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
    let mut pattern = false;
    let files = args.contains(&"--files");
    let mut words = args.iter().copied();
    while let Some(arg) = words.next() {
        if arg == "--" {
            pattern |= words.len() > 0;
            if words.any(|s| s == "-") {
                return None;
            }
            break;
        }
        if !arg.starts_with('-') {
            pattern = true;
            continue;
        }
        if matches!(
            arg,
            "-n" | "-i"
                | "-ni"
                | "-in"
                | "-nF"
                | "-Fn"
                | "-nw"
                | "-wn"
                | "-F"
                | "-w"
                | "-s"
                | "-S"
                | "-l"
                | "-H"
                | "--files"
                | "--files-with-matches"
                | "--line-number"
                | "--ignore-case"
                | "--fixed-strings"
                | "--word-regexp"
                | "--case-sensitive"
                | "--smart-case"
                | "--no-heading"
                | "--hidden"
                | "--with-filename"
        ) || ["-A", "-B", "-C", "-m"]
            .iter()
            .any(|prefix| arg.strip_prefix(prefix).is_some_and(number))
        {
            continue;
        }
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        let value = inline
            .or_else(|| words.next())
            .filter(|s| !s.is_empty() && !s.starts_with('-'))?;
        match flag {
            "-e" | "--regexp" => pattern = true,
            "-g" | "--glob" | "--iglob" | "-t" | "-T" | "--type" | "--type-not" => {}
            "-A" | "-B" | "-C" | "-m" | "--after-context" | "--before-context" | "--context"
            | "--max-count"
                if number(value) => {}
            "--color" if value == "never" => {}
            _ if developer::rg_sort(flag, value) => {}
            _ => return None,
        }
    }
    (pattern || files).then_some(
        if files || args.contains(&"-l") || args.contains(&"--files-with-matches") {
            "file-list"
        } else {
            "rg"
        },
    )
}

fn native(words: &[&str], out_string_only: bool) -> Option<&'static str> {
    let (program, args) = words.split_first()?;
    let name = program.strip_suffix(".exe").unwrap_or(program);
    let mut normalized = words.to_vec();
    normalized[0] = name;
    match name {
        "rg" => ripgrep(args),
        "git" => {
            let command = args.strip_prefix(&["--no-pager"]).unwrap_or(args);
            if let ["ls-files", rest @ ..] = command {
                return developer::options(rest,
                    "--others --exclude-standard --cached --modified --deleted --deduplicate --full-name -o -c -m -d --",
                    &[], developer::path).then_some("file-list");
            }
            let end = words.iter().position(|s| *s == "--").unwrap_or(words.len());
            // Only the explicit final rendering of a simple numstat is a
            // display. Don't infer that a row count or another pipe is one.
            if out_string_only && normalized[..end] == ["git", "diff", "--numstat"] {
                return Some("git-diff");
            }
            match developer::family(&normalized[..end])? {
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
        _ => None,
    }
}

fn classify(stages: &[Vec<&str>]) -> Option<(&'static str, bool, bool)> {
    use powershell::Shape;
    let (first, rest) = stages.split_first()?;
    let (mut shape, format, mut ps) = match first[0].to_ascii_lowercase().as_str() {
        "get-content" if powershell::content(&first[1..]) => (Shape::Text, "file-read", true),
        "get-process" if powershell::process(&first[1..]) => (Shape::Processes, "ops-table", true),
        _ if !rest.is_empty() => {
            let out_string_only =
                matches!(rest, [last] if last[0].eq_ignore_ascii_case("out-string"));
            (Shape::Text, native(first, out_string_only)?, false)
        }
        _ => return None,
    };
    for (index, stage) in rest.iter().enumerate() {
        match stage.as_slice() {
            // A second rg may only keep or discard complete numbered lines
            // from stdin. Never accept a path, a second numbering, or a
            // transformation such as --only-matching here.
            ["rg" | "rg.exe", "-i", pattern]
                if index == 0
                    && rest.len() == 2
                    && rest[1][0].eq_ignore_ascii_case("select-object")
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
                shape = shape.next(stage)?;
                ps = true;
            }
        }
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
    if script.redirected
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
    for segment in segments {
        let Some(words) = stage(command, segment) else {
            return Passthrough;
        };
        if excluded(&basename(words[0])) || machine_output(&words[1..]) {
            return Passthrough;
        }
        stages.push(words);
    }
    let Some((format, ps, render)) = classify(&stages) else {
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
    Rewritten(proposal)
}

use super::Family;
use std::path::Path;

pub(super) fn literal(word: &str) -> &str {
    for quote in ['\'', '"'] {
        if let Some(inner) = word
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    word
}

fn words(mut command: &str) -> Option<Vec<&str>> {
    if command.is_empty() || command.len() > 2048 || command.ends_with(' ') {
        return None;
    }
    let mut result = Vec::new();
    while !command.is_empty() {
        if result.len() == 48 {
            return None;
        }
        let width = match command.chars().next()? {
            quote @ ('\'' | '"') => {
                let end = command[1..].find(quote)? + 1;
                let inner = &command[1..end];
                if inner.ends_with('\\') || inner.contains(['\'', '"']) || !pattern(inner) {
                    return None;
                }
                end + 1
            }
            _ => {
                let end = command.find(' ').unwrap_or(command.len());
                if end == 0
                    || !command[..end].chars().all(|ch| {
                        ch.is_alphanumeric()
                            || "._:/=,~-".contains(ch)
                            || cfg!(windows) && ch == '\\'
                    })
                {
                    return None;
                }
                end
            }
        };
        result.push(&command[..width]);
        command = &command[width..];
        if !command.is_empty() {
            command = command.strip_prefix(' ')?;
        }
    }
    Some(result)
}

fn operand(word: &str) -> bool {
    let word = literal(word);
    !word.is_empty()
        && !word.starts_with(['-', '/', ':', '\\', ' '])
        && !word.ends_with(' ')
        && !word.contains(":/")
        && !word.contains(":\\")
        && !word.split(['/', '\\']).any(|part| part.trim_end() == "..")
        && word.chars().all(|ch| {
            ch.is_alphanumeric() || " ._-/:()".contains(ch) || cfg!(windows) && ch == '\\'
        })
}

pub(super) fn path(word: &str) -> bool {
    operand(word) && !word.contains(':')
}

fn pattern(word: &str) -> bool {
    let word = literal(word);
    !word.is_empty()
        && !word.starts_with('-')
        && word
            .chars()
            .all(|ch| ch.is_alphanumeric() || " ._:/|*+?^[]()\\,=-".contains(ch))
}

pub(super) fn count(word: &str) -> bool {
    word.parse::<u16>().is_ok_and(|number| number > 0)
}

fn decimal(word: &str) -> Option<u32> {
    if word.bytes().all(|b| b.is_ascii_digit()) {
        word.parse().ok()
    } else {
        None
    }
}

fn revision(word: &str) -> bool {
    path(word) || word.strip_prefix("HEAD~").is_some_and(count)
}

fn jobs(word: &str) -> bool {
    word.strip_prefix("-j").is_some_and(count)
}

pub(super) type Validator = fn(&str) -> bool;

pub(super) fn options<'arg>(
    args: &[&'arg str],
    switches: &str,
    values: &[(&str, Validator)],
    mut positional: impl FnMut(&'arg str) -> bool,
) -> bool {
    let mut args = args.iter().copied();
    while let Some(word) = args.next() {
        if switches.split_ascii_whitespace().any(|flag| flag == word) {
            continue;
        }
        let (name, inline) = word
            .split_once('=')
            .map_or((word, None), |(key, value)| (key, Some(value)));
        if let Some((_, validate)) = values.iter().find(|(key, _)| *key == name) {
            if !inline.or_else(|| args.next()).is_some_and(*validate) {
                return false;
            }
        } else if !positional(word) {
            return false;
        }
    }
    true
}

fn cargo(args: &[&str], command: &str) -> bool {
    let split = args
        .iter()
        .position(|word| *word == "--")
        .unwrap_or(args.len());
    if let Some(extra) = args.get(split + 1..) {
        match command {
            "clippy" if matches!(extra, ["-D" | "-W", "warnings"]) => {}
            "test"
                if !extra.is_empty()
                    && options(
                        extra,
                        "--nocapture --show-output --exact --ignored --include-ignored",
                        &[
                            ("--test-threads", count),
                            ("--skip", operand),
                            ("--format", |v| v == "pretty"),
                            ("--color", |v| v == "never"),
                        ],
                        operand,
                    ) => {}
            _ => return false,
        }
    }
    let features: Validator = |word| literal(word).split(',').all(operand);
    options(
        &args[..split],
        "--locked --offline --frozen --release --workspace --all --all-features \
             --all-targets --no-default-features --lib --bins --tests --examples \
             --benches --doc --no-run --no-fail-fast --quiet -q --verbose -v",
        &[
            ("-p", operand),
            ("--package", operand),
            ("--test", operand),
            ("--bin", operand),
            ("--features", features),
            ("-F", features),
            ("--manifest-path", path),
            ("--color", |value| value == "never"),
            ("--message-format", |value| {
                matches!(value, "short" | "human")
            }),
            ("-j", count),
            ("--jobs", count),
            ("--target", path),
            ("--example", operand),
            ("--bench", operand),
            ("--profile", operand),
            ("--exclude", operand),
        ],
        if command == "test" {
            |word| operand(word) || jobs(word)
        } else {
            jobs
        },
    )
}

pub(super) struct GitCommand<'a> {
    pub command: &'a str,
    pub args: &'a [&'a str],
    pub no_pager: bool,
    cwd: Option<&'a str>,
    git_dir: Option<&'a str>,
}

/// Keep routing separate from option validation. Otherwise an unsupported
/// directory could send a known Git verb to the opt-in generic filter.
pub(super) fn git_command<'a>(args: &'a [&'a str]) -> Option<GitCommand<'a>> {
    let (mut cwd, mut git_dir, mut no_pager) = (None, None, false);
    let mut words = args.iter();
    while let Some(&word) = words.next() {
        match word {
            "--no-pager" if !no_pager => no_pager = true,
            "-C" if cwd.is_none() => cwd = Some(*words.next()?),
            "--git-dir" if git_dir.is_none() => git_dir = Some(*words.next()?),
            _ if git_dir.is_none() && word.starts_with("--git-dir=") => {
                git_dir = word.strip_prefix("--git-dir=");
            }
            _ if word.starts_with('-') => return None,
            command => {
                return Some(GitCommand {
                    command,
                    args: words.as_slice(),
                    no_pager,
                    cwd,
                    git_dir,
                });
            }
        }
    }
    None
}

impl GitCommand<'_> {
    pub fn valid_dirs(&self, input: SearchInput) -> bool {
        [self.cwd, self.git_dir]
            .into_iter()
            .flatten()
            .all(|dir| path(dir) || input != SearchInput::Developer && absolute_directory(dir))
    }
}

fn absolute_directory(dir: &str) -> bool {
    let relative = match dir.as_bytes() {
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic() => &dir[3..],
        [b'/', ..] => &dir[1..],
        _ => return false,
    };
    path(relative)
}

pub(super) fn git(git: GitCommand<'_>, input: SearchInput) -> Option<Family> {
    if !git.valid_dirs(input) {
        return None;
    }
    let GitCommand { command, args, .. } = git;
    if command == "grep" {
        return search(args, Search::Git, input).map(|_| Family::Rg);
    }
    match (command, args) {
        ("branch", switches)
            if switches.iter().all(|flag| {
                matches!(
                    *flag,
                    "--list"
                        | "-a"
                        | "--all"
                        | "-r"
                        | "--remotes"
                        | "-v"
                        | "-vv"
                        | "-avv"
                        | "--no-color"
                )
            }) =>
        {
            return Some(Family::OpsTable);
        }
        ("worktree", ["list"] | ["list", "--verbose"]) | ("tag", ["--list"]) => {
            return Some(Family::OpsTable);
        }
        ("stash", ["list"]) => return Some(Family::GitLog),
        _ => {}
    }
    let split = args
        .iter()
        .position(|word| *word == "--")
        .unwrap_or(args.len());
    if args
        .get(split + 1..)
        .is_some_and(|paths| !paths.iter().all(|word| input.path(word)))
    {
        return None;
    }
    let args = &args[..split];
    let limit: Validator = |word| {
        revision(word)
            || word
                .strip_prefix("-n")
                .or_else(|| word.strip_prefix('-'))
                .is_some_and(count)
    };
    let context: Validator = |word| {
        revision(word)
            || word
                .strip_prefix("-U")
                .is_some_and(|value| value.parse::<u16>().is_ok())
    };
    let lines: Validator = |word| word.parse::<u16>().is_ok();
    match command {
        "status" => options(
            args,
            "-s --short --branch -b -sb -bs --no-color --no-renames --untracked-files=no \
             --untracked-files=normal --untracked-files=all -uno -unormal -uall \
             --show-stash",
            &[],
            path,
        )
        .then_some(Family::GitStatus),
        "diff" => options(
            args,
            "--cached --staged --no-color --color=never --no-ext-diff --no-renames --stat \
             --shortstat --check --summary --minimal --patience --ignore-space-at-eol \
             --ignore-space-change --ignore-all-space -w -b",
            &[("--unified", lines), ("-U", lines)],
            context,
        )
        .then_some(Family::GitDiff),
        "log" => options(
            args,
            "--all --oneline --no-merges --first-parent --graph --decorate --no-decorate \
             --stat --no-color --color=never --reverse",
            &[("-n", count), ("--max-count", count)],
            limit,
        )
        .then_some(Family::GitLog),
        "show" => options(
            args,
            "--stat --summary --no-color --color=never --oneline --no-patch",
            &[],
            revision,
        )
        .then_some(Family::GitLog),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Search {
    Rg,
    Git,
    Grep,
}

/// The developer command recognizer has a small literal grammar. Native
/// argv can contain arbitrary regex punctuation and absolute paths, and
/// display pipelines have already been checked by the shell lexer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SearchInput {
    Developer,
    Native,
    Pipeline,
}

fn argument(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-') && !value.contains(['\r', '\n', '\0'])
}

impl SearchInput {
    fn number(self, value: &str, zero: bool) -> bool {
        value.bytes().all(|b| b.is_ascii_digit())
            && value.parse::<u16>().is_ok_and(|n| {
                if self == Self::Pipeline {
                    n <= 10_000
                } else {
                    zero || n > 0
                }
            })
    }

    fn pattern(self, value: &str) -> bool {
        if self == Self::Developer {
            pattern(value)
        } else {
            argument(value)
        }
    }

    fn path(self, value: &str) -> bool {
        if self == Self::Developer {
            path(value)
        } else {
            argument(value)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SearchOutput {
    Matches,
    Files,
}

pub(super) fn ripgrep(args: &[&str], input: SearchInput) -> Option<SearchOutput> {
    search(args, Search::Rg, input)
}

fn search(mut args: &[&str], tool: Search, input: SearchInput) -> Option<SearchOutput> {
    let rg = tool == Search::Rg;
    let files = rg && args.contains(&"--files");
    let mut list = false;
    let mut numbered = false;
    let mut found = false;
    let mut has_path = false;
    let mut unrestricted = 0;
    while let Some((&word, rest)) = args.split_first() {
        args = rest;
        match word {
            "--" => {
                if !found && !files {
                    let (needle, paths) = args.split_first()?;
                    if !input.pattern(needle) {
                        return None;
                    }
                    args = paths;
                    found = true;
                }
                if !args.iter().all(|word| input.path(word)) {
                    return None;
                }
                has_path |= !args.is_empty();
                break;
            }
            "--files" if rg => {}
            "--files-with-matches" if rg => list = true,
            "--smart-case"
            | "--case-sensitive"
            | "--no-heading"
            | "--hidden"
            | "--word-regexp"
            | "--no-ignore"
            | "--max-columns-preview"
            | "--stats"
            | "--pcre2"
            | "--with-filename"
                if rg => {}
            "--column" if rg || tool == Search::Git => {}
            "--line-number" => numbered = true,
            "--ignore-case" | "--fixed-strings" => {}
            "-P" | "--perl-regexp" | "--no-color" if tool == Search::Git => {}
            "-E" | "--extended-regexp" if !rg => {}
            "-r" | "--recursive" | "-H" | "--with-filename" if tool == Search::Grep => {}
            "-rn" | "-nr" | "-rin" | "-rni" | "-nri" | "-nH" | "-Hn" | "-rnE"
                if tool == Search::Grep =>
            {
                numbered = true
            }
            "-n" | "-ni" | "-in" | "-nF" | "-Fn" | "-nw" | "-wn" if !rg => numbered = true,
            "-i" | "-F" | "-w" if !rg => {}
            _ if word.starts_with('-') => {
                // Only flags without operands can be freely combined. Never
                // accept a cluster just because it contains a known flag.
                if rg
                    && !word.starts_with("--")
                    && word.len() > 1
                    && word[1..].chars().all(|c| {
                        matches!(c, 'n' | 'i' | 'F' | 'w' | 's' | 'S' | 'H' | 'l' | 'P' | 'u')
                    })
                {
                    unrestricted += word.matches('u').count();
                    if unrestricted > 3 {
                        return None;
                    }
                    list |= word.contains('l');
                    continue;
                }
                if ["-A", "-B", "-C", "-m"].iter().any(|prefix| {
                    word.strip_prefix(prefix)
                        .is_some_and(|n| input.number(n, false))
                }) || rg
                    && ["-M", "-d"].iter().any(|prefix| {
                        word.strip_prefix(prefix)
                            .is_some_and(|n| input.number(n, true))
                    })
                {
                    continue;
                }
                let (name, value) = if let Some(pair) = word.split_once('=') {
                    pair
                } else {
                    let (&value, tail) = args.split_first()?;
                    args = tail;
                    (word, value)
                };
                match name {
                    "-e" | "--regexp" if !files && input.pattern(value) => found = true,
                    "-A" | "-B" | "-C" | "-m" | "--after-context" | "--before-context"
                    | "--context" | "--max-count"
                        if input.number(value, false) => {}
                    "-M" | "-d" | "--max-columns" | "--max-depth"
                        if rg && input.number(value, true) => {}
                    "-g" | "--glob" | "--iglob"
                        if rg
                            && input.pattern(value)
                            && (input != SearchInput::Developer
                                || !literal(value).contains("..")) => {}
                    "-t" | "-T" | "--type" | "--type-not" if rg && input.path(value) => {}
                    "--sort" | "--sortr"
                        if rg
                            && matches!(
                                literal(value),
                                "none" | "path" | "modified" | "accessed" | "created"
                            ) => {}
                    "--color" if tool != Search::Git && value == "never" => {}
                    _ => return None,
                }
            }
            _ if !files
                && !found
                && (word != "." || input != SearchInput::Developer)
                && input.pattern(word) =>
            {
                found = true
            }
            _ if (files || found) && input.path(word) => has_path = true,
            _ => return None,
        }
    }
    if files {
        return (!list).then_some(SearchOutput::Files);
    }
    if !found || !rg && !numbered || tool == Search::Grep && !has_path {
        return None;
    }
    Some(if list {
        SearchOutput::Files
    } else {
        SearchOutput::Matches
    })
}

fn python(words: &[&str]) -> Option<Family> {
    match words {
        ["uv", "pip", "list" | "check"]
        | ["uv", "tree", "--frozen" | "--locked"]
        | ["poetry", "show", "--tree"] => return Some(Family::OpsTable),
        ["poetry", "check"] | ["poetry", "check", "--lock"] => return Some(Family::Developer),
        _ => {}
    }
    let words = words
        .strip_prefix(&["uv", "run", "--no-sync"])
        .unwrap_or(words);
    let words = match words {
        ["python" | "python3" | "py", "-m", rest @ ..] => rest,
        ["unittest", ..] => return None,
        _ => words,
    };
    let (tool, args) = words.split_first()?;
    match *tool {
        "pip" | "pip3" if matches!(args, ["check"] | ["list"] | ["list", "--local"]) => {
            Some(Family::OpsTable)
        }
        "black" if args.contains(&"--check") && options(args, "--check --quiet -q", &[], path) => {
            Some(Family::Developer)
        }
        "flake8" if args.iter().all(|word| path(word)) => Some(Family::Developer),
        "pytest" | "py.test" => options(
            args,
            "-q --quiet -v -vv --verbose -x -s --disable-warnings --no-header --no-summary \
             --strict-markers --strict-config --lf --ff -ra -rs -rx",
            &[
                ("-k", pattern),
                ("-m", pattern),
                ("--maxfail", count),
                ("--durations", |v| decimal(v).is_some()),
                ("--tb", |v| {
                    matches!(v, "short" | "long" | "auto" | "line" | "no")
                }),
                ("--color", |v| v == "no"),
                ("--ignore", path),
            ],
            operand,
        )
        .then_some(Family::Pytest),
        "unittest" => options(
            args,
            "-v -q -f -b --verbose --quiet --failfast",
            &[("-s", path), ("-t", path), ("-k", pattern), ("-p", pattern)],
            operand,
        )
        .then_some(Family::Developer),
        "ruff" => match args {
            ["check", rest @ ..] | ["format", "--check", rest @ ..]
                if options(rest, "--no-cache --quiet -q --verbose -v", &[], path) =>
            {
                Some(Family::Developer)
            }
            _ => None,
        },
        "mypy" if !args.is_empty() => options(
            args,
            "--strict --show-error-codes --no-color-output --pretty",
            &[],
            path,
        )
        .then_some(Family::Developer),
        _ => None,
    }
}

fn shard(value: &str) -> bool {
    let Some((index, total)) = value.split_once('/') else {
        return false;
    };
    matches!((decimal(index), decimal(total)), (Some(i), Some(n)) if i > 0 && i <= n)
}

// This is a veto only. Scripts can use reporters without --test, and the
// generic display hint lowercases and splits even a single script argument
// like "x --test hello". Only the argv parser below can opt into NodeTest.
pub(super) fn may_emit_node_test_output(args: &[&str]) -> bool {
    args.iter().any(|arg| {
        arg.starts_with("--test-reporter")
            || arg.starts_with("--test_reporter")
            || arg
                .split_whitespace()
                .any(|s| s.eq_ignore_ascii_case("--test"))
    })
}

fn node_test(args: &[&str], file: Validator) -> bool {
    let mut test = false;
    let mut reporter = false;
    let mut args = args.iter().copied();
    while let Some(word) = args.next() {
        match word {
            "--test" if !test => {
                test = true;
                continue;
            }
            "--test-only" => continue,
            // A positional before --test selects a script. Node stops parsing
            // options at the first file, even when running tests.
            _ if !word.starts_with('-') => return test && file(word) && args.all(file),
            _ => {}
        }
        let (key, value) = word
            .split_once('=')
            .map_or_else(|| (word, args.next()), |(key, value)| (key, Some(value)));
        let Some(value) = value else { return false };
        let valid = match key {
            "--test-reporter" if !reporter => {
                reporter = true;
                matches!(value, "spec" | "tap")
            }
            "--test-concurrency" => count(value),
            "--test-name-pattern" | "--test-skip-pattern" => pattern(value),
            "--test-timeout" => decimal(value).is_some_and(|ms| ms <= i32::MAX as u32),
            "--test-shard" => shard(value),
            _ => false,
        };
        if !valid {
            return false;
        }
    }
    test
}

// Native argv can include absolute paths. Display producers still use the
// narrower literal path grammar above.
pub(super) fn native_node_test(args: &[&str]) -> bool {
    node_test(args, argument)
}

fn javascript(words: &[&str]) -> bool {
    let task: Validator = |word| {
        matches!(
            word,
            "build"
                | "test"
                | "test:unit"
                | "test:integration"
                | "check"
                | "lint"
                | "typecheck"
                | "type-check"
                | "format:check"
        )
    };
    match words {
        ["bun", "test", args @ ..] => options(
            args,
            "--only --bail",
            &[
                ("--test-name-pattern", pattern),
                ("-t", pattern),
                ("--timeout", count),
            ],
            path,
        ),
        ["deno", "test", args @ ..] => {
            options(args, "--no-check --quiet", &[("--filter", pattern)], path)
        }
        ["deno", "check" | "lint", args @ ..] | ["deno", "fmt", "--check", args @ ..] => {
            args.iter().all(|arg| path(arg))
        }
        ["bun", "run", name] => task(name),
        ["npm", "test"] => !cfg!(windows),
        ["npm" | "pnpm" | "yarn", "run", name] | ["pnpm" | "yarn", name] => {
            !cfg!(windows) && task(name)
        }
        ["node", script, args @ ..] if path(script) => node_script(literal(script), args),
        [tool, args @ ..] if !cfg!(windows) => js_tool(tool, args),
        _ => false,
    }
}

fn node_script(script: &str, args: &[&str]) -> bool {
    let script = Path::new(script);
    let script = script.strip_prefix(".").unwrap_or(script);
    let entrypoints = [
        ("node_modules/typescript/bin/tsc", "tsc"),
        ("node_modules/eslint/bin/eslint.js", "eslint"),
        ("node_modules/vitest/vitest.mjs", "vitest"),
        ("node_modules/jest/bin/jest.js", "jest"),
        ("node_modules/prettier/bin/prettier.cjs", "prettier"),
    ];
    entrypoints
        .iter()
        .any(|(file, tool)| script == Path::new(file) && js_tool(tool, args))
}

fn js_tool(tool: &str, args: &[&str]) -> bool {
    match args {
        ["--noEmit", flags @ ..] if tool == "tsc" => options(
            flags,
            "--skipLibCheck --strict",
            &[
                ("-p", path),
                ("--project", path),
                ("--pretty", |value| value == "false"),
            ],
            |_| false,
        ),
        _ if tool == "eslint" => !args.is_empty() && args.iter().all(|arg| path(arg)),
        ["--check", files @ ..] if tool == "prettier" => {
            !files.is_empty() && files.iter().all(|file| path(file))
        }
        ["--ci", flags @ ..] if tool == "jest" => options(
            flags,
            "--runInBand --no-cache --silent --verbose",
            &[("-t", pattern), ("--testNamePattern", pattern)],
            path,
        ),
        ["run", flags @ ..] if tool == "vitest" => options(
            flags,
            "--no-color --silent",
            &[("-t", pattern), ("--testNamePattern", pattern)],
            path,
        ),
        _ => false,
    }
}

pub(super) fn duration(word: &str) -> bool {
    ["ms", "s", "m", "h"]
        .iter()
        .any(|unit| word.strip_suffix(unit).is_some_and(count))
}

fn build(words: &[&str]) -> bool {
    match words {
        ["cargo", "tree", args @ ..] => options(
            args,
            "--locked --offline --workspace --all-features --no-default-features --duplicates -d",
            &[
                ("-p", operand),
                ("--package", operand),
                ("--depth", count),
                ("--target", path),
                ("-i", operand),
                ("--invert", operand),
            ],
            |_| false,
        ),
        ["cargo", "nextest", "run", args @ ..] => cargo(args, "nextest"),
        ["rustfmt", "--check", files @ ..] if !files.is_empty() => {
            files.iter().all(|file| path(file))
        }
        ["zig", "build"] | ["zig", "build", "test"] => true,
        ["mix", "test"] if !cfg!(windows) => true,
        ["zig", "test", file] | ["php", "-l", file] | ["ruby", "-c", file] => path(file),
        ["meson", "test", args @ ..] => options(
            args,
            "--print-errorlogs --no-rebuild",
            &[("-C", path), ("-j", count)],
            path,
        ),
        ["bazel" | "bazelisk", "build" | "test", targets @ ..] if !targets.is_empty() => {
            targets.iter().all(|target| {
                target.strip_prefix("//").is_some_and(|label| {
                    label == "..."
                        || operand(label) && !label.contains("::") && !label.contains(' ')
                })
            })
        }
        ["dart" | "flutter", "analyze" | "test", args @ ..] if !cfg!(windows) => {
            args.iter().all(|word| path(word))
        }
        ["phpunit", args @ ..] | ["rspec", args @ ..] | ["bundle", "exec", "rspec", args @ ..]
            if !cfg!(windows) =>
        {
            args.iter().all(|word| path(word))
        }
        ["go", "build" | "vet" | "test", args @ ..] => options(
            args,
            "-v -short -race -cover -failfast -shuffle=on -shuffle=off",
            &[
                ("-count", count),
                ("-parallel", count),
                ("-run", pattern),
                ("-skip", pattern),
                ("-p", count),
                ("-timeout", duration),
            ],
            path,
        ),
        ["dotnet", "test" | "build", args @ ..] => options(
            args,
            "--no-restore --no-build --nologo --no-incremental",
            &[
                ("-c", operand),
                ("--configuration", operand),
                ("-f", operand),
                ("--framework", operand),
                ("-v", verbosity),
                ("--verbosity", verbosity),
                ("--filter", pattern),
            ],
            path,
        ),
        ["cmake", "--build", dir, args @ ..] if path(dir) => options(
            args,
            "--verbose -v",
            &[
                ("-j", count),
                ("--parallel", count),
                ("--config", operand),
                ("--target", |name| matches!(name, "all" | "test" | "check")),
            ],
            jobs,
        ),
        ["ctest", args @ ..] => options(
            args,
            "--output-on-failure --verbose -V -VV --stop-on-failure",
            &[
                ("--test-dir", path),
                ("-C", operand),
                ("-R", pattern),
                ("-E", pattern),
                ("-L", pattern),
                ("-j", count),
                ("--parallel", count),
            ],
            jobs,
        ),
        ["ninja" | "make", args @ ..] => {
            options(args, "", &[("-j", count), ("-C", path)], |word| {
                jobs(word) || matches!(word, "all" | "build" | "check" | "test" | "lint")
            })
        }
        ["mvn", args @ ..] if !cfg!(windows) => {
            args.iter()
                .any(|arg| matches!(*arg, "compile" | "test" | "verify"))
                && args.iter().all(|arg| {
                    matches!(
                        *arg,
                        "-B" | "-q" | "compile" | "test" | "verify" | "--batch-mode"
                    )
                })
        }
        ["gradle", args @ ..] if !cfg!(windows) => {
            args.iter()
                .any(|arg| matches!(*arg, "build" | "check" | "test"))
                && args.iter().all(|arg| {
                    matches!(
                        *arg,
                        "build"
                            | "check"
                            | "test"
                            | "--no-daemon"
                            | "--console=plain"
                            | "--offline"
                    )
                })
        }
        ["swift", "build" | "test", args @ ..] => options(
            args,
            "--skip-build --parallel",
            &[
                ("--filter", pattern),
                ("-j", count),
                ("--package-path", path),
            ],
            jobs,
        ),
        _ => false,
    }
}

fn verbosity(word: &str) -> bool {
    matches!(
        word,
        "q" | "quiet" | "m" | "minimal" | "n" | "normal" | "d" | "detailed"
    )
}

pub(super) fn family(words: &[&str]) -> Option<Family> {
    match words {
        ["cargo", "fmt", args @ ..]
            if matches!(
                *args,
                ["--check"] | ["--all", "--check"] | ["--", "--check"] | ["--all", "--", "--check"]
            ) =>
        {
            Some(Family::Developer)
        }
        [
            "cargo",
            command @ ("test" | "build" | "check" | "clippy"),
            args @ ..,
        ] if cargo(args, command) => Some(if *command == "test" {
            Family::CargoTest
        } else {
            Family::CargoBuild
        }),
        ["git", args @ ..] => git(git_command(args)?, SearchInput::Developer),
        ["rg", args @ ..] => ripgrep(args, SearchInput::Developer).map(|_| Family::Rg),
        ["grep", args @ ..] if !cfg!(windows) => {
            search(args, Search::Grep, SearchInput::Developer).map(|_| Family::Rg)
        }
        [
            "npm" | "pnpm" | "yarn",
            "test",
            "--",
            "--ci" | "--run" | "--runInBand",
        ] if !cfg!(windows) => Some(Family::Developer),
        ["npm" | "pnpm", "list" | "ls", rest @ ..] if !cfg!(windows) => options(
            rest,
            "--all --long --dev --prod",
            &[("--depth", |word| word.parse::<u16>().is_ok())],
            |_| false,
        )
        .then_some(Family::OpsTable),
        ["yarn" | "pnpm", "why", package] if !cfg!(windows) && path(package) => {
            Some(Family::OpsTable)
        }
        ["dotnet", "list", "package", rest @ ..] | ["dotnet", "package", "list", rest @ ..]
            if matches!(*rest, [] | ["--include-transitive"]) =>
        {
            Some(Family::OpsTable)
        }
        ["go", "list", "-m", "all"] => Some(Family::OpsTable),
        ["node", args @ ..] if node_test(args, path) => Some(Family::NodeTest),
        _ if javascript(words) || build(words) => Some(Family::Developer),
        _ => python(words).or_else(|| super::operations::family(words)),
    }
}

pub(super) fn shell_family(command: &str) -> Option<Family> {
    family(&words(command)?)
}

#[cfg(test)]
pub(crate) fn codex_command(command: &str) -> bool {
    shell_family(command).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn shell_and_native_argv_agree_after_quote_removal() {
        for (command, expected) in [
            ("git -C 'test project' diff -U0 HEAD~1", Family::GitDiff),
            ("git --no-pager log -12 --graph", Family::GitLog),
            (
                "cargo test --features core,ui -- --skip slow",
                Family::CargoTest,
            ),
            (
                "uv run --no-sync pytest -k 'fast and not db'",
                Family::Pytest,
            ),
            ("rg -n -A2 'fn (open|read)' --glob '*.rs' src", Family::Rg),
            ("rg -n --sort path assert_eq tests", Family::Rg),
            ("rg --sort=modified -n -C 2 needle src", Family::Rg),
            ("rg -n --hidden --sortr=path needle src", Family::Rg),
            (
                "node --test --test-name-pattern 'one case'",
                Family::NodeTest,
            ),
            (
                "node --test-reporter spec --test-shard=1/2 --test --test-timeout 90000 tests/api.js",
                Family::NodeTest,
            ),
            (
                "node --test-timeout=0 --test --test-reporter=tap --test-shard 2/2 --test-only",
                Family::NodeTest,
            ),
            ("node --test-reporter=tap --test", Family::NodeTest),
            ("node --test --test-reporter spec", Family::NodeTest),
            (
                "node --test-timeout 2147483647 --test --test-concurrency 2 --test-skip-pattern slow",
                Family::NodeTest,
            ),
            (
                "pytest --tb short --color no --verbose --durations=0 tests/test_api.py",
                Family::Pytest,
            ),
            (
                "python -m pytest --tb=short --color=no --durations 0 -vv",
                Family::Pytest,
            ),
            (
                "cargo test --color never -- --format pretty --test-threads 2",
                Family::CargoTest,
            ),
            (
                "cargo test --color=never -- --format=pretty --color never",
                Family::CargoTest,
            ),
            (
                "node ./node_modules/vitest/vitest.mjs run",
                Family::Developer,
            ),
            (
                "ctest --test-dir 'build dir' --output-on-failure",
                Family::Developer,
            ),
        ] {
            assert_eq!(shell_family(command), Some(expected), "{command}");
            let argv = words(command)
                .unwrap()
                .into_iter()
                .map(|word| OsString::from(literal(word)))
                .collect::<Vec<_>>();
            assert_eq!(Family::from_argv(&argv), expected, "{command}");
            assert!(expected.can_filter(&argv, false), "{command}");
            assert_eq!(Family::for_gate(command), expected, "{command}");
            if expected == Family::GitDiff || expected == Family::GitLog {
                assert_eq!(
                    expected.can_filter(&argv, true),
                    command.contains("--no-pager")
                );
            }
        }
    }

    #[test]
    fn search_producers_share_options_and_keep_the_host_pipeline_intact() {
        use crate::compact::{RewriteOutcome::*, rewrite_command};
        for (command, format) in [
            (
                "rg -n --no-ignore --max-columns 160 --max-columns-preview --max-depth=4 --column --stats --pcre2 hit src",
                "rg",
            ),
            (
                "rg -nPuu -d3 -M120 --hidden --sort path -g '*.rs' -C2 hit src",
                "rg",
            ),
            ("rg -uuu --max-columns=80 --max-depth 2 -n hit src", "rg"),
            (
                "rg --files -uu --no-ignore --max-depth 3 -g '*.rs' src",
                "file-list",
            ),
            ("git --git-dir=.git grep -n hit HEAD -- src", "rg"),
            (
                "git --no-pager -C 'test project' --git-dir .git grep -n -C2 --column hit abc1234 -- src",
                "rg",
            ),
        ] {
            assert_eq!(shell_family(command), Some(Family::Rg), "{command}");
            let argv = words(command)
                .unwrap()
                .into_iter()
                .map(|word| OsString::from(literal(word)))
                .collect::<Vec<_>>();
            assert_eq!(Family::from_argv(&argv), Family::Rg, "{command}");
            assert!(Family::Rg.can_filter(&argv, false), "{command}");
            assert_eq!(
                Family::Rg.can_filter(&argv, true),
                !command.starts_with("git ") || command.contains("--no-pager"),
                "{command}"
            );

            let input = format!("{command} | head -n 12");
            let filter = format!("keel compact --format {format}");
            let proposed = format!("{input} | {filter}");
            assert_eq!(
                rewrite_command(&input, &[], &[]),
                Rewritten(proposed.clone())
            );
            for rule in [command, "head -n 12", &filter, &proposed] {
                assert_eq!(
                    rewrite_command(&input, &[rule.into()], &[]),
                    Denied,
                    "{rule}"
                );
            }
        }
    }

    #[test]
    fn search_producers_reject_malformed_values_and_non_display_flags() {
        use crate::compact::{RewriteOutcome::Passthrough, rewrite_command};
        for command in [
            "rg -n --max-depth -1 hit src",
            "rg -n --max-columns --stats hit src",
            "rg --max-columns=bad -n hit src",
            "rg --max-columns-preview=1 hit src",
            "rg --column --stats --pre cat hit src",
            "rg -nPuu0 hit src",
            "rg -nPuuu --binary hit src",
            "rg -uuuu hit src",
            "rg --files --null src",
            "rg --files -g --json src",
            "rg --no-ignore -e --json src",
            "rg --stats --replace x hit src",
            "git --git-dir=.git grep -n --open-files-in-pager hit",
            "git --git-dir .git grep -n -z hit HEAD",
            "git -C repo --git-dir=.git grep -n --no-ignore hit",
            "git --git-dir= grep -n hit HEAD",
            "git --git-dir --no-pager grep -n hit HEAD",
            "git -C .. --git-dir=.git grep -n hit HEAD",
            "git --git-dir=.git diff --numstat",
        ] {
            assert_eq!(shell_family(command), None, "{command}");
            let argv = command
                .split_whitespace()
                .map(OsString::from)
                .collect::<Vec<_>>();
            let family = Family::from_argv(&argv);
            assert_ne!(family, Family::Generic, "{command}");
            assert!(!family.can_filter(&argv, false), "{command}");
            let input = format!("{command} | head -n 5");
            assert_eq!(rewrite_command(&input, &[], &[]), Passthrough, "{command}");
        }
    }

    #[test]
    fn sorting_does_not_enable_machine_or_invalid_search_flags() {
        // Native arguments can contain punctuation and absolute paths outside
        // the shell command recognizer's grammar.
        for sort in ["--sort path", "--sortr=modified"] {
            let mut argv = vec![OsString::from("rg"), OsString::from("-n")];
            argv.extend(sort.split_whitespace().map(OsString::from));
            argv.extend([OsString::from("assert_eq!"), OsString::from("/repo/tests")]);
            assert!(Family::Rg.can_filter(&argv, false));
            argv.push("--json".into());
            assert!(!Family::Rg.can_filter(&argv, false));
        }
        for command in [
            "rg -n --sort bogus needle src",
            "rg --sort path --json needle src",
            "rg -n --sortr=path --null needle src",
            "rg --sort=path --pre other needle src",
            "git grep -n --sort path needle",
        ] {
            assert_eq!(Family::for_gate(command), Family::Generic, "{command}");
        }
    }

    #[test]
    fn shell_limits_apply_to_bytes_and_whole_words() {
        let bounded = format!("rg -n '{}'", "x".repeat(2040));
        assert_eq!(bounded.len(), 2048);
        assert!(codex_command(&bounded));
        assert!(!codex_command(&bounded.replacen('x', "中文", 1)));
        let many = format!("rg -n 'one pattern'{}", " src".repeat(45));
        assert!(codex_command(&many));
        assert!(!codex_command(&format!("{many} src")));
        for suffix in [
            " | more",
            " > result",
            " && exit",
            "; exit",
            " $(pwd)",
            " \x60pwd\x60",
            "\r\nwhoami",
        ] {
            assert!(!codex_command(&format!(
                "rg -n 'fn (read|write)' src{suffix}"
            )));
        }
    }
}

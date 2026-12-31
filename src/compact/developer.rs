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
                        &[("--test-threads", count), ("--skip", operand)],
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

fn git(args: &[&str]) -> Option<Family> {
    let args = match args {
        ["-C", dir, rest @ ..] if path(dir) => rest,
        _ => args,
    };
    let (command, args) = args
        .strip_prefix(&["--no-pager"])
        .unwrap_or(args)
        .split_first()?;
    if *command == "grep" {
        return search(args, Search::Git).then_some(Family::Rg);
    }
    match (*command, args) {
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
        .is_some_and(|paths| !paths.iter().all(|word| path(word)))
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
    match *command {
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

pub(super) fn rg_sort(name: &str, value: &str) -> bool {
    matches!(name, "--sort" | "--sortr")
        && matches!(
            literal(value),
            "none" | "path" | "modified" | "accessed" | "created"
        )
}

fn search(mut args: &[&str], tool: Search) -> bool {
    let mut numbered = false;
    let mut found = false;
    let mut has_path = false;
    while let Some((&word, rest)) = args.split_first() {
        args = rest;
        match word {
            "-n" | "--line-number" => numbered = true,
            "-ni" | "-in" | "-nF" | "-Fn" | "-nw" | "-wn" => numbered = true,
            "-i" | "-F" | "-w" | "--ignore-case" | "--fixed-strings" => {}
            "-E" | "--extended-regexp" if tool != Search::Rg => {}
            "-r" | "--recursive" | "-H" | "--with-filename" if tool == Search::Grep => {}
            "-rn" | "-nr" | "-rin" | "-rni" | "-nri" | "-nH" | "-Hn" | "-rnE"
                if tool == Search::Grep =>
            {
                numbered = true
            }
            "-S" | "-s" | "--smart-case" | "--case-sensitive" | "--no-heading" | "--hidden"
            | "--word-regexp"
                if tool == Search::Rg => {}
            "--" => {
                if !found {
                    let Some((needle, paths)) = args.split_first() else {
                        return false;
                    };
                    if !pattern(needle) {
                        return false;
                    }
                    args = paths;
                    found = true;
                }
                if !args.iter().all(|word| path(word)) {
                    return false;
                }
                has_path |= !args.is_empty();
                break;
            }
            _ if word.starts_with('-') => {
                if ["-A", "-B", "-C", "-m"]
                    .iter()
                    .any(|prefix| word.strip_prefix(prefix).is_some_and(count))
                {
                    continue;
                }
                let (name, inline) = word
                    .split_once('=')
                    .map_or((word, None), |(key, value)| (key, Some(value)));
                let value = if let Some(value) = inline {
                    value
                } else {
                    let Some((value, tail)) = args.split_first() else {
                        return false;
                    };
                    args = tail;
                    value
                };
                match name {
                    "-e" | "--regexp" if pattern(value) => found = true,
                    "-A" | "-B" | "-C" | "-m" | "--after-context" | "--before-context"
                    | "--context" | "--max-count"
                        if count(value) => {}
                    "-g" | "--glob" | "--iglob"
                        if tool == Search::Rg
                            && pattern(value)
                            && !literal(value).contains("..") => {}
                    "-t" | "-T" | "--type" | "--type-not"
                        if tool == Search::Rg && operand(value) => {}
                    _ if tool == Search::Rg && rg_sort(name, value) => {}
                    "--color" if tool != Search::Git && value == "never" => {}
                    _ => return false,
                }
            }
            _ if !found && word != "." && pattern(word) => found = true,
            _ if found && path(word) => has_path = true,
            _ => return false,
        }
    }
    found && (tool == Search::Rg || numbered) && (tool != Search::Grep || has_path)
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
            "-q -v -vv -x -s --disable-warnings --no-header --no-summary --strict-markers \
             --strict-config --lf --ff -ra -rs -rx --tb=short --tb=long --tb=auto \
             --tb=line --tb=no --color=no",
            &[
                ("-k", pattern),
                ("-m", pattern),
                ("--maxfail", count),
                ("--durations", count),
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
        ["git", args @ ..] => git(args),
        ["rg", args @ ..] => search(args, Search::Rg).then_some(Family::Rg),
        ["grep", args @ ..] if !cfg!(windows) => search(args, Search::Grep).then_some(Family::Rg),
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
        ["node", "--test", args @ ..] => options(
            args,
            "--test-only",
            &[
                ("--test-concurrency", count),
                ("--test-name-pattern", pattern),
                ("--test-skip-pattern", pattern),
            ],
            path,
        )
        .then_some(Family::NodeTest),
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

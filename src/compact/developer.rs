use super::Family;
use std::ffi::OsString;

fn operand(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with(['-', '/', ':'])
        && !word.contains(":/")
        && !word.split('/').any(|part| part == "..")
        && word
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/' | ':'))
}

fn count(word: &str) -> bool {
    word.parse::<u16>().is_ok_and(|number| number > 0)
}

pub(super) fn developer_log(words: &[&str]) -> bool {
    match words {
        ["bun" | "deno", "test", args @ ..] => args.iter().all(|word| operand(word)),
        ["cargo", "fmt", "--check"] | ["cargo", "fmt", "--all", "--check"] => true,
        ["go", "build", args @ ..] => args.iter().all(|word| *word == "-v" || operand(word)),
        ["go", "test" | "vet", args @ ..] => args.iter().all(|word| {
            matches!(*word, "-v" | "-short" | "-race" | "-count=1" | "-cover") || operand(word)
        }),
        ["dotnet", "test" | "build", args @ ..] => args.iter().all(|word| {
            matches!(
                *word,
                "--no-restore" | "--no-build" | "--nologo" | "-c" | "--configuration"
            ) || operand(word)
        }),
        ["python" | "python3", "-m", "unittest", args @ ..] => args
            .iter()
            .all(|word| matches!(*word, "-v" | "-q" | "-f" | "-s" | "-t") || operand(word)),
        ["ruff", "check", args @ ..] | ["ruff", "format", "--check", args @ ..] => {
            args.iter().all(|word| operand(word))
        }
        ["mypy", args @ ..] => !args.is_empty() && args.iter().all(|word| operand(word)),
        ["npm" | "pnpm" | "yarn", "test"]
        | [
            "npm" | "pnpm" | "yarn",
            "run",
            "build" | "lint" | "test" | "typecheck",
        ] => !cfg!(windows),
        _ => false,
    }
}

fn cargo(mut args: &[&str], command: &str) -> bool {
    while let Some((&word, rest)) = args.split_first() {
        args = rest;
        match word {
            "--" if command == "clippy" => return matches!(args, ["-D" | "-W", "warnings"]),
            "--" if command == "test" => {
                return !args.is_empty()
                    && args.iter().all(|flag| {
                        matches!(*flag, "--nocapture" | "--show-output" | "--exact")
                            || flag.strip_prefix("--test-threads=").is_some_and(count)
                    });
            }
            "-p" | "--package" | "--test" | "--bin" | "--features" | "--manifest-path" => {
                let Some((value, tail)) = args.split_first() else {
                    return false;
                };
                if !operand(value) {
                    return false;
                }
                args = tail;
            }
            "-j" | "--jobs" => {
                let Some((value, tail)) = args.split_first() else {
                    return false;
                };
                if !count(value) {
                    return false;
                }
                args = tail;
            }
            "--locked"
            | "--offline"
            | "--frozen"
            | "--release"
            | "--workspace"
            | "--all"
            | "--all-features"
            | "--all-targets"
            | "--no-default-features"
            | "--lib"
            | "--bins"
            | "--tests"
            | "--examples"
            | "--benches"
            | "--doc"
            | "--no-run"
            | "--no-fail-fast"
            | "--quiet"
            | "-q" => {}
            _ if command == "test" && operand(word) => {}
            _ => return false,
        }
    }
    true
}

fn git(words: &[&str]) -> bool {
    let words = words.strip_prefix(&["--no-pager"]).unwrap_or(words);
    let Some((&command, mut args)) = words.split_first() else {
        return false;
    };
    if !matches!(command, "status" | "diff" | "log" | "show" | "grep") {
        return false;
    }
    if command == "grep" {
        return args.contains(&"-n") && search_args(args);
    }
    while let Some((&word, rest)) = args.split_first() {
        args = rest;
        match word {
            "--" => return args.iter().all(|item| operand(item)),
            "-n" if command == "log" => {
                let Some((number, tail)) = args.split_first() else {
                    return false;
                };
                if !count(number) {
                    return false;
                }
                args = tail;
            }
            "--no-color" => {}
            "--staged" | "--cached" | "--no-ext-diff" | "--no-renames" if command == "diff" => {}
            "--stat" if matches!(command, "diff" | "show" | "log") => {}
            "--all" | "--oneline" | "--no-merges" if command == "log" => {}
            _ if operand(word) && !word.contains(':') => {}
            _ => return false,
        }
    }
    true
}

fn quoted(word: &str) -> Option<&str> {
    for quote in ['\'', '"'] {
        if let Some(inner) = word
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
            && !inner.is_empty()
            && !inner.starts_with(['-', '/'])
            && !inner.contains("..")
            && inner
                .chars()
                .all(|ch| ch.is_alphanumeric() || "._:/|*+-?".contains(ch))
        {
            return Some(inner);
        }
    }
    None
}

fn search_args(mut args: &[&str]) -> bool {
    let mut pattern = false;
    while let Some((&word, rest)) = args.split_first() {
        args = rest;
        match word {
            "-n" | "-i" | "-F" | "-w" | "--line-number" | "--ignore-case" | "--fixed-strings" => {}
            "-g" => {
                let Some((value, tail)) = args.split_first() else {
                    return false;
                };
                if !operand(value) && quoted(value).is_none() {
                    return false;
                }
                args = tail;
            }
            _ if (operand(word) || quoted(word).is_some()) && word != "." && !pattern => {
                pattern = true
            }
            _ if pattern && operand(word) => {}
            _ => return false,
        }
    }
    pattern
}

pub(crate) fn codex_command(command: &str) -> bool {
    if command.len() > 2048 {
        return false;
    }
    let words = command.split(' ').collect::<Vec<_>>();
    if words.len() > 48 || words.contains(&"") {
        return false;
    }
    let accepted = match words.as_slice() {
        [
            "cargo",
            subcommand @ ("test" | "build" | "check" | "clippy"),
            args @ ..,
        ] => cargo(args, subcommand),
        ["git", args @ ..] => git(args),
        ["rg", args @ ..] => search_args(args),
        ["pytest", args @ ..] | ["python" | "python3", "-m", "pytest", args @ ..] => {
            args.iter().all(|word| {
                matches!(
                    *word,
                    "-v" | "-vv" | "-q" | "-x" | "-k" | "-m" | "--disable-warnings"
                ) || operand(word)
            })
        }
        ["node", "--test", args @ ..] => args.iter().all(|word| operand(word)),
        _ => developer_log(&words),
    };
    if !accepted {
        return false;
    }
    let argv = words
        .iter()
        .map(|word| OsString::from(quoted(word).unwrap_or(word)))
        .collect::<Vec<_>>();
    Family::from_argv(&argv).can_filter(&argv, false)
}

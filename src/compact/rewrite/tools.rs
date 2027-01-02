//! Literal producers only. The host retains the original command, including
//! package-manager shims which cannot be launched as native tools on Windows.
use crate::compact::{Family, developer, operations};

pub(super) fn format(words: &[&str]) -> Option<&'static str> {
    let (&program, args) = words.split_first()?;
    if words
        .iter()
        .any(|s| s.contains(['\'', '"', '$', '`', '\r', '\n', '*']))
    {
        return None;
    }
    if program == "gh" {
        operations::github_display(args)?;
        return Some(if args.first() == Some(&"api") {
            "gh-source"
        } else {
            "gh-view"
        });
    }
    if words.iter().any(|s| s.contains('?')) {
        return None;
    }
    let manager = if cfg!(windows) {
        program.strip_suffix(".cmd").unwrap_or(program)
    } else {
        program
    };
    if matches!(manager, "npm" | "pnpm" | "yarn") {
        return script(manager, args).then_some("developer");
    }
    match words {
        [
            "cargo",
            "test" | "check" | "build" | "clippy" | "fmt" | "nextest",
            ..,
        ]
        | [
            "node" | "pytest" | "py.test" | "vitest" | "jest" | "tsc" | "rustfmt",
            ..,
        ]
        | ["python" | "python3", "-m", "pytest", ..]
        | ["bun", "test", ..] => match developer::family(words)? {
            Family::CargoBuild => Some("cargo-build"),
            Family::CargoTest => Some("cargo-test"),
            Family::NodeTest => Some("node-test"),
            Family::Pytest => Some("pytest"),
            Family::Developer => Some("developer"),
            _ => None,
        },
        _ => None,
    }
}

fn script(manager: &str, args: &[&str]) -> bool {
    let (task, flags) = match args {
        ["run" | "run-script", task, flags @ ..] => (*task, flags),
        [task, flags @ ..] if manager != "npm" || *task == "test" => (*task, flags),
        _ => return false,
    };
    match task {
        "build" | "check" | "lint" | "typecheck" | "type-check" | "format:check" => {
            flags.is_empty()
        }
        "test" | "test:unit" | "test:integration" => {
            if flags.is_empty() {
                return true;
            }
            let flags = match flags {
                ["--", rest @ ..] => rest,
                _ if manager != "npm" => flags,
                _ => return false,
            };
            !flags.is_empty()
                && flags
                    .iter()
                    .all(|flag| matches!(*flag, "--ci" | "--run" | "--runInBand" | "--watch=false"))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::compact::{RewriteOutcome::*, rewrite_command};

    #[test]
    fn bounded_producers_only_append_a_filter_and_obey_all_denials() {
        for (source, format) in [
            ("cargo test --locked -p core -- --nocapture", "cargo-test"),
            ("cargo test --color never -- --format pretty", "cargo-test"),
            ("cargo clippy --workspace -- -D warnings", "cargo-build"),
            ("cargo check --all-targets", "cargo-build"),
            (
                "cargo check --workspace --message-format short",
                "cargo-build",
            ),
            (
                "cargo clippy --message-format=human -- -D warnings",
                "cargo-build",
            ),
            ("cargo fmt --all -- --check", "developer"),
            (
                "node --test --test-concurrency=3 tests/main.js",
                "node-test",
            ),
            ("node --test --test-reporter=tap", "node-test"),
            (
                "node --test --test-reporter spec --test-timeout=5000",
                "node-test",
            ),
            (
                "node --test-reporter=spec --test --test-shard 2/3",
                "node-test",
            ),
            (
                "node --test-reporter tap --test-timeout 0 --test --test-shard=1/2",
                "node-test",
            ),
            ("npm run build", "developer"),
            ("npm test -- --runInBand", "developer"),
            ("pnpm run test:unit -- --run", "developer"),
            ("yarn typecheck", "developer"),
            ("python -m pytest -q tests", "pytest"),
            (
                "pytest --tb short --color no --verbose --durations=0",
                "pytest",
            ),
            ("gh -R org/repo run list --branch main -L 5", "gh-view"),
            ("gh run view 123 --log-failed --exit-status", "gh-view"),
            ("gh pr diff 32 --repo org/repo", "gh-view"),
            ("gh pr view 32 --comments", "gh-view"),
            ("gh issue view 29 -c", "gh-view"),
            (
                "gh api repos/org/repo/contents/src/lib.rs -H 'Accept: application/vnd.github.raw+json'",
                "gh-source",
            ),
            (
                "gh api --method GET -H 'Accept: application/vnd.github.raw' /repos/org/repo/contents/README.md",
                "gh-source",
            ),
            (
                "gh api 'repos/org/repo/contents/src/lib.rs?ref=release/v1.3.2' -H 'Accept: application/vnd.github.raw+json'",
                "gh-source",
            ),
            (
                "gh api -H 'Accept: application/vnd.github.raw' \"repos/org/repo/contents/README.md?ref=main\"",
                "gh-source",
            ),
        ] {
            let original = format!("{source} | tail -n 40");
            let filter = format!("keel compact --format {format}");
            let candidate = format!("{original} | {filter}");
            assert_eq!(
                rewrite_command(&original, &[], &[]),
                Rewritten(candidate.clone()),
                "{original}"
            );
            assert_eq!(rewrite_command(&candidate, &[], &[]), Passthrough);
            for deny in [source, "tail -n 40", &filter, &candidate] {
                assert_eq!(
                    rewrite_command(&original, &[deny.into()], &[]),
                    Denied,
                    "{deny}"
                );
            }
            for excluded in [source.split_whitespace().next().unwrap(), "tail", "keel"] {
                assert_eq!(
                    rewrite_command(&original, &[], &[excluded.into()]),
                    Passthrough
                );
            }
        }
    }

    #[test]
    fn github_ref_is_bounded_even_when_quoted() {
        for length in [255, 256] {
            let line = format!(
                "gh api 'repos/org/repo/contents/lib.rs?ref={}' -H 'Accept: application/vnd.github.raw' | head -20",
                "v".repeat(length)
            );
            assert_eq!(
                matches!(rewrite_command(&line, &[], &[]), Rewritten(_)),
                length == 255
            );
        }
    }

    #[test]
    fn ambiguous_machine_mutating_interactive_and_dynamic_forms_bypass() {
        for source in [
            "cargo fmt",
            "cargo fmt --check -- --emit files",
            "cargo watch -x test",
            "cargo test --message-format=json",
            "cargo check --message-format json",
            "cargo clippy --message-format=json-diagnostic-rendered-ansi",
            "cargo check --message-format=unknown",
            "cargo clippy --message-format short --message-format json",
            "cargo test -- --format terse",
            "cargo test --format pretty",
            "cargo test --color always -- --format pretty",
            "cargo test --color never -- --format json",
            "cargo build --config tools.toml",
            "cargo run",
            "cargo test --features $env:FLAG",
            "node --test --test-reporter=junit",
            "node --test-reporter ./custom.mjs --test",
            "node --test-reporter=spec --test --test-reporter tap",
            "node --test --test-reporter-destination stdout",
            "node --test --test-shard 3/2",
            "node --test-timeout=-1 --test",
            "node script.js --test --test-reporter spec",
            "node --test-only script.js --test",
            "node --test --watch",
            "node scripts/task.js",
            "npm run format",
            "npm run dev",
            "npm test -- --watch",
            "pnpm test -- --update",
            "pnpm install",
            "npx vitest",
            "pytest --pdb",
            "pytest --tb bogus",
            "pytest --color yes",
            "pytest --durations=-1",
            "pytest --junitxml=report.xml",
            "gh run view --log-failed",
            "gh run view 31 --log",
            "gh run watch 31",
            "gh run view 31 --log-failed --json jobs",
            "gh run list --limit 0",
            "gh run list --limit 10001",
            "gh run list --template text",
            "gh pr merge 7",
            "gh pr diff 31 --patch",
            "gh pr view 31 --web",
            "gh issue view",
            "gh issue view 9 --jq .",
            "gh issue view 4 -R org/repo --repo other/repo",
            "gh pr view $(id)",
            "gh api repos/org/repo/contents/readme.md",
            "gh api repos/org/repo/contents/a.rs -H 'Authorization: fixture'",
        ] {
            let line = format!("{source} | tail -n 20");
            assert!(
                !matches!(rewrite_command(&line, &[], &[]), Rewritten(_)),
                "{line}"
            );
        }
        for args in [
            "repos/org/repo/contents/a.rs --method POST",
            "repos/org/repo/contents/a.rs -X GET --method GET",
            "repos/org/repo/contents/a.rs -H 'X-Test: fixture'",
            "repos/org/repo/contents/a.rs --hostname example.invalid",
            "repos/org/repo/contents/a.rs --input -",
            "repos/org/repo/contents/a.rs -f ref=main",
            "repos/org/repo/contents/a.rs --paginate",
            "repos/org/repo/contents/a.rs --jq .",
            "repos/org/repo/contents/a.rs?ref=main",
            "'repos/org/repo/contents/a.rs?ref='",
            "'repos/org/repo/contents/a.rs?ref=release//foo'",
            "'repos/org/repo/contents/a.rs?ref=../main'",
            "'repos/org/repo/contents/a.rs?ref=dev?ref=main'",
            "'repos/org/repo/contents/a.rs?ref=dev&ref=main'",
            "'repos/org/repo/contents/a.rs?raw=1'",
            "'repos/org/repo/contents/a.rs?ref=dev%26secret=test'",
            "'repos/org/repo/contents/a.rs?ref=$env:TAG'",
            "'repos/org/repo/contents/a.rs?ref={branch}'",
            "repos/org/repo/contents/../a.rs",
            "repos/org/repo/contents/.env",
            "repos/org/repo/contents/output.json",
            "repos/org/repo/contents/archive.zip",
            "repos/{owner}/{repo}/contents/a.rs",
            "repos/org/repo/actions/secrets",
        ] {
            let line = format!("gh api {args} -H 'Accept: application/vnd.github.raw' | head -20");
            assert!(
                !matches!(rewrite_command(&line, &[], &[]), Rewritten(_)),
                "{line}"
            );
        }
    }
}

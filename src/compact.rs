pub(crate) mod config;
mod developer;
pub(crate) mod filters;
mod formats;
mod operations;
mod reducer;
pub(crate) mod rewrite;
mod runner;
pub(crate) mod win_exec;

#[cfg(test)]
pub(crate) use developer::codex_command;
pub use formats::Family;
pub use reducer::{Outcome, Reducer, Summary, finish};
pub use rewrite::{RewriteOutcome, rewrite_command};
pub use runner::{Completion, filter, run};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Profile {
    #[default]
    Compact,
    Safe,
    Balanced,
    Aggressive,
    Full,
}

impl std::str::FromStr for Profile {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "compact" => Ok(Self::Compact),
            "safe" => Ok(Self::Safe),
            "balanced" => Ok(Self::Balanced),
            "aggressive" => Ok(Self::Aggressive),
            "full" => Ok(Self::Full),
            _ => Err(()),
        }
    }
}

impl Profile {
    fn from_env() -> Option<Self> {
        match std::env::var("KEEL_COMPACT_PROFILE").as_deref() {
            Err(std::env::VarError::NotPresent) => None,
            Ok(value) => Some(value.parse().unwrap_or(Self::Safe)),
            Err(_) => Some(Self::Safe),
        }
    }

    // Verification and oversized streams use the legacy block formatter.
    fn streaming(self) -> Self {
        if self == Self::Compact {
            Self::Balanced
        } else {
            self
        }
    }

    fn current() -> Self {
        Self::from_env().unwrap_or_default().streaming()
    }
}

impl Family {
    fn transcript_stream(
        self,
        stream: crate::compact_store::Stream,
    ) -> crate::compact_store::Stream {
        if matches!(self, Self::OpsTable | Self::OpsLog)
            && std::env::var("KEEL_COMPACT_STORAGE").as_deref() != Ok("full")
        {
            return crate::compact_store::Stream::default();
        }
        stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn developer_progress_reduces_without_hiding_diagnostics_or_skip_evidence() {
        for (command, success) in [
            ("go test -v ./...", "--- PASS: TestTypical (0.01s)"),
            ("python -m unittest -v", "test_run (example.TestRun) ... ok"),
            ("dotnet test", "Passed example.TestRun [15 ms]"),
            ("bun test", "(pass) handles ordinary inputs [0.17ms]"),
            (
                "cmake --build build --parallel 4",
                "[ 42%] Building CXX object src/main.cpp.o",
            ),
            ("ninja -C build -j4", "[1/9] Building C object src/main.c.o"),
            (
                "ctest --test-dir build",
                "1/5 Test #1: auth ........   Passed    0.01 sec",
            ),
            (
                "node node_modules/vitest/vitest.mjs run",
                "✓ auth.test.ts (3 tests) 18ms",
            ),
            #[cfg(not(windows))]
            (
                "gradle test --no-daemon",
                "> Task :app:compileJava UP-TO-DATE",
            ),
        ] {
            assert!(codex_command(command));
            let family = Family::for_gate(command);
            assert_eq!(family, Family::Developer);
            let mut stdout = Reducer::new(family);
            for _round in 0..100 {
                stdout.push(format!("{success}\n").as_bytes());
            }
            stdout.push(b"SKIP missing fixture\nFAILED important test\n");
            let summary = finish(stdout, Reducer::new(family), Outcome::default(), 16000);
            assert!(summary.output.contains("SKIP missing fixture"));
            assert!(summary.output.contains("FAILED important test"));
            assert!(summary.output.contains("100 routine lines omitted"));
        }
    }

    #[test]
    fn successful_names_must_not_crowd_out_execution_or_totals() {
        let family = Family::for_gate("cargo test --locked");
        let probe = |name: &str, marker: &str| {
            let mut stdout = Reducer::new(family);
            for index in 0..4000 {
                if index == 2000 {
                    stdout.push(marker.as_bytes());
                }
                stdout.push(format!("test tests::{name}_{index} ... ok\n").as_bytes());
            }
            stdout.push(
                b"test result: ok. 4000 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
            );
            finish(stdout, Reducer::new(family), Outcome::default(), 16_000)
        };
        for name in [
            "ordinary",
            "timeout_case",
            "skips_duplicate",
            "failed_assertion",
            "panic_on_error",
        ] {
            let skipped = probe(name, "SKIP PostgreSQL integration: DATABASE_URL is unset\n");
            let executed = probe(name, "EXECUTED PostgreSQL integration: body ran\n");
            assert!(skipped.output.contains("SKIP PostgreSQL"), "{name}");
            assert!(executed.output.contains("EXECUTED PostgreSQL"), "{name}");
            assert_ne!(skipped.output, executed.output);
            for summary in [skipped, executed] {
                assert!(summary.output.contains("4000 passed; 0 failed; 0 ignored"));
                assert!(summary.output_chars < 300);
            }
        }
    }

    #[test]
    fn independent_byte_streams_survive_a_long_gate() {
        let family = Family::for_gate("cargo test --locked");
        let start = "\x1b[31merror[E0425]\x1b[0m: 变量 🦀\r\n   --> src/early.rs:4:2\r\n";
        let noise = "test successful_case ... ok\r\n";
        let signal = "EXECUTED PostgreSQL\n";
        let total = "test result: FAILED. 0 passed; 1 failed; 0 ignored\n";
        let mut out = Reducer::new(family);
        let mut err = Reducer::new(family);
        for byte in start.bytes() {
            err.push(&[byte]);
        }
        out.push(signal.as_bytes());
        for _ in 0..20_000 {
            out.push(noise.as_bytes());
        }
        out.push(total.as_bytes());
        let outcome = Outcome {
            exit_code: 101,
            ..Outcome::default()
        };
        let summary: Summary = finish(out, err, outcome, 16_000);
        assert_eq!(summary.family, "cargo-test");
        assert_eq!(summary.outcome, outcome);
        assert!(summary.retained.is_none());
        assert!(summary.output.contains("变量 🦀"));
        assert!(summary.output.contains("src/early.rs:4:2"));
        assert!(summary.output.contains(signal));
        assert!(summary.output.contains(total));
        assert_eq!(
            summary.input_chars,
            (start.chars().count() + signal.len() + noise.len() * 20_000 + total.len()) as u64
        );
        assert_eq!(summary.output_chars, summary.output.chars().count() as u64);
        assert!(summary.output_chars < 16_000);
    }
}

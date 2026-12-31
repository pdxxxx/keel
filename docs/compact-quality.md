# Measuring Compact quality

Run the public CLI suite from the repository root with the locked dependencies available offline.

```sh
cargo test --offline --locked --test compact_bench -- --nocapture
cargo clippy --offline --locked --test compact_bench -- -D warnings
rustfmt --edition 2024 --check --config skip_children=true tests/compact_bench.rs
```

The CLI suite generates its inputs locally, runs native fixtures in isolated repositories, and checks argument forwarding, exit status, evidence and recovery. The 29-case benchmark measures the sum of displayed Unicode scalar values including recovery hints against the sum of input lengths. Operations tables and service logs use aggregate counts only. For each eligible saved original the test checks byte-exact recovery.

## Sorted search and Cargo replay

Run `cargo test --offline --locked --test compact_bench sorted_search_and_windows_cargo_replay -- --nocapture` to check the built-in policy on 1,440 sorted ripgrep matches and 23 successful Cargo suites with Windows progress lines and nested Keel recovery hints. The check verifies the rewrite, child arguments, one execution, summary content and byte-exact recovery from the outer short ID. Display counts include both streams and the recovery hint.

For a side-by-side comparison, set `KEEL_BENCH_RTK` to the absolute path of the [RTK 1.4.0 executable](https://github.com/rtk-ai/rtk/releases/tag/v1.4.0) for that test. The fixture supplies the same matches using the filename delimiter requested by each CLI. The test prints both display character counts separately from the 29-case Keel benchmark. With the variable unset, it runs the Keel checks alone.

## Streaming and recovery checks

Run `cargo test --offline --locked --bin keel -- compact::runner::stream_tests` for the bounded encoder checks. These exercise Git reconstruction, Unicode and column preservation, repeated hits, ambiguity handling and diagnostic markers. Run `cargo test --offline --locked --test compact_store --test compact_select` for CLI recovery and selectors. Storage unit tests also check legacy migration, rollback on corruption, cleanup, concurrent writers and post-flush credit.

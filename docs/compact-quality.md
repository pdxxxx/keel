# Measuring Compact quality

Run the public CLI suite from the repository root with the locked dependencies available offline.

```sh
cargo test --offline --locked --test compact_bench -- --nocapture
cargo clippy --offline --locked --test compact_bench -- -D warnings
rustfmt --edition 2024 --check --config skip_children=true tests/compact_bench.rs
```

[The test](https://github.com/pdxxxx/keel/blob/main/tests/compact_bench.rs) generates all input locally. Each invocation uses a temporary marked repository and private home, disables automatic sync, and selects the profile and storage mode in the child process. The runner checks use a small fixture program compiled by `rustc` with the names `go`, `docker` and `rg`. It checks its arguments, records one invocation, writes separate streams and exits with code 43. The suite needs no services, installed hooks, real transcripts or installations of those three tools.

## Fixed comparison

The following matrix covers the legacy block profiles and passthrough. The default `compact` profile in Keel 5.0.0 uses [whole-output filters](./compact-engine.md). Measure it separately with `KEEL_COMPACT_PROFILE=compact` before drawing conclusions about its reduction or retention.

The matrix prints one JSON line per explicit `KEEL_COMPACT_PROFILE` value. Select objects with `suite == "compact_bench"` and use `profile`, `totals` and `families`. To run just the matrix, including the fallback comparisons, use

```sh
cargo test --offline --locked --test compact_bench -- profile_matrix --exact --nocapture
```

Every profile sees the same 15 cases, **19,466 Unicode scalar values and 19,873 UTF-8 bytes**. Family names describe the synthetic inputs. Several can share a [storage counter](./compact-storage.md).

| Family | Cases | Input scalars | Evidence checked |
| --- | ---: | ---: | --- |
| rg | 4 | 3,408 | Repeated and distinct numbered hits, columns, Windows path with Unicode and spaces, CRLF context before and after, separators and ambiguous locations |
| git-status | 1 | 1,398 | Branch, exact XY pairs, conflicts, two renames and path order |
| git-diff | 2 | 844 | Two hunks, duplicate removals, whitespace in additions, short diffstat, binary sizes, totals and repeated warnings |
| go | 1 | 1,238 | Package order, timings, cache and no-test markers, failure and source location |
| operations | 1 | 1,850 | Time bounds and count of ordinary repeats, distinct request data, repeated errors, status, location, execution, skip and totals |
| log | 2 | 8,213 | Tiny input and an 8 KiB write boundary inside a four-byte scalar |
| fallback | 1 | 396 | Unknown format with compressible input |
| machine | 3 | 2,119 | JSON records, NUL separators and a native machine flag on otherwise reducible text |

The long log contributes over two fifths of the input. The matrix deliberately includes unchanged, unprofitable and bypassed samples. Its distribution is synthetic. Compare any retained-output cohort independently and report the population and eligibility rules for each.

## Reading the numbers

For each family and the entire profile, calculate `reduction = 1 - sum(outputChars) / sum(inputChars)`. Apply the same formula to bytes for `byteReduction`. A value of 0.1 means 10% fewer characters or bytes respectively. Summing cases before dividing weights each input character equally. Averaging family or case percentages would change that weighting.

- `inputChars`, `outputChars`, `inputBytes` and `outputBytes` count both streams. Display includes all annotations, legends, whitespace and line endings. Every native fixture ends stdout with LF and checks stderr byte for byte.
- `growthChars` and `growthBytes` sum positive increases case by case. Savings elsewhere cannot hide growth. `unchangedCases` counts exact copies. `reducedCases` requires both measures to shrink. `hits` counts those reductions that also pass display evidence checks. `evidenceFailures` counts cases that fail those checks, including any change under `full`.
- The matrix requests full storage. `recoverable` counts cases with a listed original. Each is read once via `output show <id> --full`. `successfulRecoveries` requires identical original bytes. `deliveryChars` and `deliveryBytes` report the extra cost of those reads separately. Add them to display totals only when modeling a reader who retrieves every available original. They exclude metadata queries.
- Read the test exit status too. A JSON row describes the display and recovery measurements. The suite also checks meter accuracy, invalid-profile fallback, native execution and selector behavior.

## Acceptance

`safe`, `balanced`, `aggressive` and `full` share the corpus. An unknown profile must reproduce `safe`. The invalid-value comparison stays outside the totals. The full profile must reproduce the input exactly. Balanced and aggressive must reduce the long path context and short-status fixtures. There is no minimum aggregate percentage.

The separate numbered-match test prints `suite == "numbered_matches"` rows for storage off and counts-only. Aggressive must reduce this input while preserving every location and the common text. In the matrix, distinct hits that share a prefix must expand back to the exact original from the displayed legend and rows.

Additional checks outside the denominator cover oversized records, invalid bytes, terminal escapes, payload absence with counts-only and disabled storage, and deliberate damage to the display evidence. Recovery checks exercise inclusive `--lines`, `--full`, literal `--match` with regex punctuation, and `--errors`. They compare original records including mixed line endings and a final line without LF. A miss earns no recovery credit. Repeated successful reads across selectors and plain or JSON delivery share one credit per original.

For a reference point, the 4.12.0 CLI measured **16,840 displayed scalars and 17,215 bytes** on this corpus with the balanced environment value. Four cases shrank, and all 11 listed originals matched. That release produced identical display totals for all four environment values and left the repeated numbered sample at 1,472 bytes. It rejected `--match` and `--errors`. Use the same corpus and denominator when comparing a new build.

## Cross-file reference checks

Run the standalone checks with

```sh
cargo test --offline --locked --test compact_bench -- cross_file:: --nocapture
```

These checks stay outside the 15-case benchmark. The `rg_cross_file` JSON rows compare the display with the input and the safe profile on two synthetic layouts. Each uses 16 files. The paired layout has two hits per file, CRLF endings and no final newline. The lone layout has one hit per file and mixes LF with CRLF. The fixtures vary columns, leading zeros, Unicode and trailing spaces.

The decoder receives only the displayed text. A same-path legend allows a row beginning with a colon to reuse the previous file path. The reference legend introduces numbered definitions. For example, `@1=blue` contributes `blue` at that location and a later `@1` contributes the same bytes. Locations and record endings belong to each hit. The tests compare both the displayed locations and the reconstructed bytes with the generated original.

`references` indicates that the display includes the reference legend. `restored` requires a successful expansion with byte-for-byte equality. A raw fallback can preserve the input while both fields are false. Separate checks cover collisions with literal marker text, diagnostic protection, machine data, profile selection, and a candidate that saves bytes but would increase the Unicode scalar count. Full-storage recovery uses the public output ID independently of the decoder.

## Mixed Git patches and numbered search hits

Run the [independent CLI checks](https://github.com/pdxxxx/keel/blob/main/tests/compact_followup.rs) with

```sh
cargo test --offline --locked --test compact_followup -- --nocapture
cargo clippy --offline --locked --test compact_followup -- -D warnings
rustfmt --check --config skip_children=true --edition 2024 tests/compact_followup.rs
```

The two positive samples have their own fixed denominator of **2,204 Unicode scalars and 2,225 UTF-8 bytes**. They stay outside the 15-case matrix. Each `compact_followup` JSON row measures both samples under one profile. The scalar and byte reductions use the corresponding summed sizes and include all legends. Each sample must shrink in both measures and expand to the exact original bytes using the display alone.

- The Git sample combines an addition, an ordinary modification and a deletion. The decoder rebuilds the header paths and uses the mode declarations to place `/dev/null`. The tests check repeated warnings, hashes, hunk locations, a removed line that resembles a header, trailing spaces and missing-newline notices.
- The search sample interleaves 16 numbered hits with unrelated rows. The decoder reads the literal suffix from the JSON string in the legend, expands marked rows and checks the advertised count. Original line and column spelling, CRLF, Unicode and the unterminated final record must survive.

The remaining tests exercise malformed patches, collisions, diagnostics, bypasses and storage. They check full original delivery twice with one recovery credit, and no listed original or recovery credit under counts-only and disabled storage. A raw fallback may still preserve all evidence while failing the required reduction and decoder checks.

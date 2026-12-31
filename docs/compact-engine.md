# Keel Compact: native text reducer

`keel compact --format cargo-test` reads stdin and writes a human-readable view. It never runs a command. Supply `cargo-build` for build, check or Clippy (`cargo-check` and `cargo-clippy` are aliases), `git-status`, `git-diff`, `git-log`, `pytest`, `node-test`, `rg`, `json` or `log`. `generic` and unknown formats copy stdin. `json` is an explicit request for a **summary**, not another machine-readable document. A compact diff is for inspection, not `git apply`.

```text
keel run -- cargo test --locked
keel run --compact -- cargo clippy --all-targets -- -D warnings
keel run --full -- git diff
keel compact --format pytest < saved-tests.txt
```

`KEEL_COMPACT_PROFILE` selects the human display once per process. The default is `balanced`. Use `safe` for exact repetition only, `aggressive` for additional reversible search factoring, or `full` for literal human input and inherited child handles. Unknown values select `safe`. Explicit JSON summaries and verification output modes take precedence. [Profile examples and marker reference](./compact-profiles.md)

## Execution and hooks

`run` requires the separator. Everything after it is literal native argv, including further `--`, `-C` or `--json` arguments. There is no shell parsing, command substitution, extra environment variable or second attempt. Windows batch files require an interpreter and are not accepted as native executables. Keel never changes the child's directory to a discovered repository root; even `keel -C ... run` targets Keel metadata, not the child's working directory.

```text
original argv
    |
    +-- full profile, --full, global --json, unsafe or default pipe --> inherit once
    |
    +-- recognized human text --> spawn once, inherit stdin
                                    |                   |
                                stdout reader       stderr reader
                                    |                   |
                                stdout only         stderr only
                                    +---------+---------+
                                              |
                                one completion + child status
```

* Without `--compact`, both outputs must be terminals to filter. Redirection, pipes, machine formats, unknown flags, interactive options and nested `keel` invocations are **not** an invitation to rewrite. `--full` forces inheritance before execution. The global Keel `--json` also disables `run` filtering.
* A host that has explicitly opted into **human display** capture may generate `keel run --compact -- <literal argv...>` for one approved, simple command. The option allows captured output, not arbitrary commands or machine flags. Do not add it to a pipeline, redirect, substitution, compound command, assignment, already wrapped command, existing RTK invocation or command needing a terminal. Never infer a safe shell rewrite by splitting a string on whitespace. `Family::for_gate` only labels already configured gates; it does not validate shell syntax or execute anything.
* The runner and the [shared host allowlist](./compact-hooks.md#what-is-rewritten) share command-specific argument checks. An explicitly wrapped native command can still accept options outside the narrower automatic rewrite rules. Terminal Git diff/log/show need `--no-pager`. Pagers, watch/debug sessions, user input, exact color or timing, or a tool that decides its behavior from a TTY need `--full` or no wrapper. Filters buffer output, not a pseudo-terminal. They preserve stream identity and order **within** each stream, not interleaving or timing across streams.
* Inherited commands use Unix `exec` or native Windows inherited handles. Filtered Windows commands run in a kill-on-close job. Filtered Unix commands forward interrupt, hangup, quit and termination signals, retaining the foreground group when stdin is a terminal. A signalled child is reflected by the wrapper on Unix. Filter and storage failures never trigger another execution or turn a failing child into success.

## What is measured

The reducer recognizes positive routine records, not a successful test run. It never counts occurrences of `FAILED` to infer a total. A compiler error without a test summary is still a compiler error. A passing harness alone is **not** proof that a database test body executed. SKIP/EXECUTED, real totals, primary diagnostics, status/coverage warnings and surrounding text have separate bounded windows, with early and late records selected together. Diagnostic context includes up to two preceding and five following ordinary lines. Character counts refer to actual Unicode scalar values, not bytes, tokens, billing or estimated savings.

* Cargo and test runners can omit routine progress and passing cases. Generic gates distinguish Rust success rows from execution evidence even for Unicode names. Ambiguous identifier characters such as combining marks keep a row in the ordinary text window instead of promoting `::skip::` or `::executed::` to proof. This does not make new commands eligible for `run` or hooks.
* In `rg` output, `:N:` marks a match and `-N-` marks context for the current path. The first match names the file. The path can carry across literal `--` separators. Numbered rows can share indentation or identical text under a counted legend. Aggressive mode also tries shared code prefixes and inclusive spans with the exact same column spelling and body.
* Git status and diffstat can show a common directory once above a group. Prepend it to each suffix and read the short-status columns as usual. In a diffstat, `+*N` and `-*N` count the original bar symbols. Git may scale these bars, so use the numeric totals for line counts.
* In a Git diff, `[a=b] PATH` stands for `diff --git a/PATH b/PATH`. After the mode and index lines, restore `--- a/PATH` and `+++ b/PATH` before the first hunk. When the legend says `new/deleted use /dev/null`, `new file mode` changes the first header to `--- /dev/null` and `deleted file mode` changes the second to `+++ /dev/null`. This view supports regular files with modes `100644` and `100755` and keeps the full hunks, warnings and end-of-file markers. In patches containing only modifications, a count between identical context lines gives the number of additional copies.
* Git logs can share the previous commit's author. In a Go test summary, replace the leading `./` in each package with the directory shown in the header. Timings, cached results and packages with no test files remain visible. In routine logs a header can give the source prefix for the following `> ` lines.
* Developer builds and tests also fold routine progress such as CMake/Ninja object compilation, CTest and Vitest passes, and Gradle up-to-date tasks. Diagnostics, warnings and skip/execution evidence take precedence over these progress patterns.
* [Operations and CI](./compact-hooks.md#operations-and-ci) use two additional display strategies. Tables shorten padding without removing rows, retaining quoted fields and declining ambiguous column counts. Logs fold adjacent matching ordinary messages, keeping the first and last records, their timestamps and the omitted count. Different service prefixes, recognized warnings, errors, HTTP error codes and execution markers break a run. A longer summary is never substituted for a shorter complete block. These views use existing `log` counters and default to no raw transcript.
* Explicit JSON summaries sample long arrays, checking decoded nested fields and individual log lines for evidence. Source spans (`file:line:column`), tab-separated arrows and nested `locations`, `stack`, `context` and `diagnostics` retain their containing entries. A coordinate object with a nonempty `file` string and nonnegative integer `line` and `column` retains its entry under any parent, including zero-based positions. Malformed, oversized or duplicate-key JSON (including escaped spellings of the same key) passes through unchanged.
* In non-JSON stdin filters and eligible native commands, an initial JSON object or array passes through byte-for-byte without a measurement or output ID. Keel checks each stream separately. Leading blank lines, indentation and an unfinished array prefix can span several blocks; Keel forwards undecided bytes unchanged. This is a prefix check, not validation of the whole document. Ordinary labels such as `[INFO]`, `[1/9]` and `[task 5]` still allow human log compaction. Use `--format json` to request a summary explicitly.
* CLI filters process up to 256 KiB plus an 8 KiB read at a time, splitting at newlines. Once a stream has produced a human-readable block, a later block beginning with a brace or other JSON-like text is forwarded unchanged along with the remainder, without losing the original capture or its counts. Oversized records and large explicit JSON also use raw forwarding. NUL, invalid UTF-8, unsupported terminal escapes and possible prompts still bypass measurement. Earlier blocks are never replayed. Use inheritance for arbitrary mixed binary/text streams.
* Search and Git filters work directly on each complete block. The candidate must shrink both UTF-8 byte and Unicode scalar counts including its legends. Unchanged eligible blocks contribute their full counts. The renderer emits each block before storage completes, so every new abbreviation can be expanded from the display alone.
* Verification uses one continuous reducer per stream, **before** any legacy tail cut. Per stream: a 256 KiB original prefix, a 4 KiB line prefix and 512-byte suffix for long lines, five 24 KiB head + 24 KiB tail windows including line metadata, and a small UTF-8 carry. Oversized lines or lost evidence have visible truncation markers. A zero or larger-than-64-Ki-character display limit uses the 64-Ki-character ceiling. Timeout/cancellation metadata and essential truncation notices can exceed a tiny requested content budget.
* Recovery is independent of those display windows. Keel streams complete eligible text to disk, stdout then stderr, inserting a newline if needed. Large single lines and explicit JSON that are forwarded without display reduction can still be recovered. Input counts exclude the synthetic separator. CLI display counts come from text emitted to each stream; a combined verification view counts its separator and markers. Invalid byte input is represented lossily for verification and never advertised as a recoverable original.
* On two terminals a successful save can print an ID on stderr. In a capture host or redirected filter, use [`keel output list`](./compact-storage.md) from the same repository. No recovery hint is inserted into either pipe. By default, complete eligible output is saved locally as plain text, including secrets, with ordinary OS permissions. Large logs consume disk space. Set `KEEL_COMPACT_STORAGE=counts` or `off` before sensitive work.

## Integration

Feed independent readers the original bytes. Drain both; call `finish` once using the actual status, not a parser-derived result:

```rust
use crate::compact::{Family, Outcome, Reducer, Summary, finish};

fn example(stdout: &[u8], stderr: &[u8], exit_code: i32) -> Summary {
    let family = Family::for_gate("cargo test --locked");
    let mut out = Reducer::new(family);
    let mut err = Reducer::new(family);
    for bytes in stdout.chunks(8192) { out.push(bytes); }
    for bytes in stderr.chunks(8192) { err.push(bytes); }
    finish(out, err, Outcome { exit_code, timed_out_ms: None, cancelled: false }, 16_000)
}
```

`Summary.output` is the display view. `run` returns the original exit status plus an optional `Completion`; `filter` returns an optional `Completion`. The CLI consumes a completion once in a real marked repository, before returning the child's status. [Verification](./compact-verify.md) records each measured gate once in its own repository. The engine itself has no storage, network, host registration, MCP execution or verification policy.

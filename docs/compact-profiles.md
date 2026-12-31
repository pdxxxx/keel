# Compact display profiles

Set `KEEL_COMPACT_PROFILE` in the environment that starts Keel. Keel reads it once per process. The same selection applies to `keel compact --format …` and eligible human output from `keel run`, including `run --compact`. Start a fresh process to change profiles.

| Value | Human display |
| --- | --- |
| `safe` | Keep individual test results, build progress, patch text and log timestamps. Shorten repeated search paths, short status directories, recognized source or package prefixes, and identical ordinary log blocks with an exact count. |
| `balanced` | Default when unset. Use routine progress and test summaries, share paths across search windows, factor exact bodies or indentation, and shorten Git framing. |
| `aggressive` | Also try inclusive spans of consecutive identical search records and longer shared text prefixes. Use the stronger rendering only when it saves both bytes and characters. |
| `full` | Copy human stdin literally and let a native child inherit its handles. These bypasses produce no Compact measurement or transcript. |

Values are case sensitive. An empty, unrecognized or undecodable value selects `safe`.

```sh
KEEL_COMPACT_PROFILE=aggressive keel run --compact -- rg -n handler src
KEEL_COMPACT_PROFILE=safe keel compact --format git-status < status.txt
```

In PowerShell, set the process variable before starting Keel.

```powershell
$env:KEEL_COMPACT_PROFILE = 'balanced'
keel run --compact -- git diff
```

## Reading search results

The original first hit identifies the file. Under `[rg :N: -N- = same path]`, restore the current path immediately before a leading `:N:` match or `-N-` context row. A literal `--` separates windows. Balanced and aggressive can carry that path across a separator. A new path or diagnostic requires a fresh full path. Bare numbered records have no implied filename.

Keel checks paths and bodies separately. For example, `src/error/planner.rs:17:08:let status = 404;` can become `:17:08:let status = 404;` after the file has been named. Words like `timeout` inside a source expression, a quoted test result or a table cell can share a path while their text stays literal. A warning, test summary, skip or execution report, or exit message keeps its full location and ends the group.

Balanced and aggressive can share identical text across numbered hits in multiple files. The legend `[rg @N=body defines; @N repeats body]` appears on its own or just after the same-path legend. In `src/a.rs:0007:09:@1=render_component(state);`, the text after `@1=` defines body 1. Read `src/b.rs:14:@1` as `src/b.rs:14:render_component(state);`. Keep each hit's own location and line ending, and copy the body exactly, including spaces. IDs run from 1 to 128 within one block. A literal body beginning with `@` and an ASCII digit disables references for that block.

Balanced and aggressive can also share one literal suffix across bare numbered hits, even when other rows fall between them. Under `[rg ~ appends ".finish_request(&workspace, options);" to 16 hits]`, read `0007:09:worker~` as `0007:09:worker.finish_request(&workspace, options);`. Decode the quoted suffix as a JSON string and replace only the final `~` on each marked row. The count covers marked hits only. Keep each line number, optional column, prefix and line ending exactly as shown. A literal body ending in `~` disables this notation for the block.

Blocks without references or a shared suffix can use the following local legends. Each applies to exactly the indicated records. Keep the first and last body of each run as written.

* `[rg next 7: = repeats previous text]` means each of the next seven rows has its own location and the same body as the preceding full row. Replace the body marker `=` with that text, including indentation and trailing spaces.
* `[rg next 9: ^ = 8 spaces]` replaces the first `^` after the location with eight spaces for the next nine rows. Balanced can also factor a shared code prefix on bare numbered rows, such as `^ expands to "let current_entry = "`. Aggressive tries longer prefixes on indented rows and rows with shared paths. Read quoted strings using Rust debug escapes, including `\t` for tabs.
* `[rg 102..139:08: repeat previous text, inclusive]` expands to one hit per line number from 102 through 139, each with column `08` and the preceding body. A dash denotes context. With a shared path, `:102..139:08:` or `-102..139-` also restores that path. Spans require consecutive decimal numbers, the same delimiter and column spelling, identical text and matching line endings for the represented rows.

Keel compares complete renderings including markers. Ambiguous paths, conflicting shorthand and protected diagnostics stay literal. Each block starts independently, so a later block can show the full path again.

## Reading Git output

* `[paths: prepend "src/core/" to next 12 suffixes]` restores the named directory in each of the next twelve path fields. Keep the original two short-status columns and separator, or the displayed long-status label. In a diffstat, place the directory after the leading space. The first file stays fully named. Renames and quoted paths interrupt directory grouping.
* `[a=b] src/lib.rs` represents an ordinary same-path change. Restore `diff --git a/src/lib.rs b/src/lib.rs` before its metadata, then `--- a/src/lib.rs` and `+++ b/src/lib.rs` before its first hunk. The two-header form shares just the initial `diff --git` line. Mode and index lines, hunk anchors, changed rows and no-newline markers retain their order. Use `run --full` for an applicable patch.
* Diffstat `+*N` and `-*N` count printed bar symbols. Read change counts from Git's numeric fields. A compact log can reuse the immediately preceding author when its header says so.

## Precedence and storage

`run --full` and global `--json` on `run` force inheritance. Machine formats and existing terminal and command checks take precedence. `compact --format json` explicitly asks for a JSON summary in every profile. Verification uses its own gate status, output modes and limits. `verify --full` retains the configured tail and `--failures-only` still filters successful gates.

Keel displays blocks before it can finish saving an original. The new search and Git legends work directly from the display with storage off, counts only, or a failed save. Counts include markers and unchanged measured runs. Storage and privacy settings are independent of the display profile. [Engine details](./compact-engine.md) · [Local storage](./compact-storage.md) · [Verification](./compact-verify.md)

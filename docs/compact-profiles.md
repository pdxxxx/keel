# Compact display profiles

Keel 5.0.0 defaults to `compact` for eligible `keel run` output and `keel compact --format …`. The `run --compact` switch permits captured output and generic filtering. It does **not** override the selected profile.

| Profile | Human display |
| --- | --- |
| `compact` | High compression. Filter each eligible stream as a whole up to 8 MiB, then fall back to `balanced` blocks for larger streams. Can omit lines, clip text and cluster similar errors. |
| `safe` | Keep individual test results, build progress, patches and timestamps. Use exact repetition counts and reversible abbreviations for recognized paths and prefixes. |
| `balanced` | Use the 4.13 block formatter with progress and test summaries, shared paths, repeated text references and shorter Git framing. |
| `aggressive` | Extend `balanced` with inclusive spans of identical search hits and longer shared prefixes when they save both bytes and characters. |
| `full` | Copy stdin unchanged and let a child inherit its streams. These bypasses produce no measurement or transcript. |

The 4.13 profiles retain reversible Git and search conventions described below. Routine progress summaries in `balanced` and `aggressive` can omit individual lines. Explicit JSON summaries can also lose detail. For exact bytes use `full` or `keel run --full -- …`.

## Configuration

Keel starts with the first readable, valid user file in this order.

1. The file named by `KEEL_COMPACT_CONFIG`, if set.
2. `~/.config/keel/compact.toml`.
3. On Windows, `%APPDATA%\keel\compact.toml`.

In a marked project, `.keel/compact.toml` then overrides the keys it supplies. Lists are replaced in full. A malformed layer or an unknown profile in a file is skipped. No files are required. These are the built-in defaults.

```toml
profile = "compact"
footer = true
max_cache_mb = 256
max_rg_per_file = 6
max_rg_total = 45
max_diff_lines = 120
max_diff_context = 1
max_log_entries = 25
max_fs_entries = 60
max_generic_lines = 60
max_line_chars = 200
passthrough_commands = []
custom_filters = []
```

`KEEL_COMPACT_PROFILE` overrides the file. Names are case sensitive. An empty, unknown or undecodable environment value selects `safe`. `KEEL_COMPACT_MAX_CACHE_MB` overrides the [cache budget](./compact-storage.md#what-is-stored). `footer = false` hides the short recovery hint for the `compact` profile.

```sh
KEEL_COMPACT_PROFILE=aggressive keel run --compact -- rg -n handler src
KEEL_COMPACT_PROFILE=safe keel compact --format git-status < status.txt
```

In PowerShell, set the variable in the process that starts Keel.

```powershell
$env:KEEL_COMPACT_PROFILE = 'balanced'
keel run --compact -- git --no-pager diff
```

### Custom filters

For a project-specific view, put the following in `.keel/compact.toml`. If starting from the defaults above, replace `passthrough_commands` and remove `custom_filters = []` before adding the array of tables.

```toml
passthrough_commands = ["my-export"]

[[custom_filters]]
name = "workspace checks"
match_command = '^npm run check($| )'
strip_lines = ['^DEBUG ']
keep_lines = ['^(step |result |DEBUG )']
max_lines = 12
head_lines = 8
tail_lines = 4
max_line_chars = 160
```

For `keel run --compact -- npm run check`, the first matching command regex takes precedence over built-in filters. Keel matches the original argv joined with spaces, without shell quoting. Stdin has no command hint. The example keeps ordinary `step` and `result` lines and drops `DEBUG` even though it matches both lists. A nonempty `keep_lines` restricts ordinary rows to matches. Recognized critical and proof lines bypass those exclusions and can exceed the window. A bad command pattern is skipped. Invalid line patterns leave the display unchanged.

`passthrough_commands` excludes executable names from [automatic rewriting](./compact-hooks.md#what-is-rewritten), ignoring case, directory and common Windows executable suffixes. For a manually wrapped command, the whole-output filter compares each entry with the exact, case-sensitive command hint or a space-delimited prefix. This setting does not disable recording.

## Reading search results

These legends apply to the 4.13 block formatter. The default whole-output view can omit hits.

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

`run --full` and global `--json` on `run` force inheritance. Command, terminal and machine-data checks still apply. [Verification](./compact-verify.md) uses a separate bounded streaming reducer. It maps `compact` to `balanced` for that path. `verify --full` keeps the configured tail limit.

[Local storage](./compact-storage.md) is separate from display. The search and Git legends can be read with storage off, with counts only or after a failed save. Only a retained transcript can restore content that the display omitted. See the [engine guide](./compact-engine.md) for stream limits.

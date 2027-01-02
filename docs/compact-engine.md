# Keel Compact

Use `run --compact` for a human view, `run --full` for exact streams and `compact --format` to read existing text. Use `rewrite` to inspect a proposed shell change offline. Neither the stdin filter nor the rewrite preview runs the supplied command.

```sh
keel run --compact -- cargo test --locked
keel run --full -- git diff
keel compact --format pytest < saved-tests.txt
keel --json rewrite 'cd app && npm test'
keel compact init --dry-run
```

Compact selects one built-in policy. Summaries can discard information. Check the actual exit status and use a retained original for details. Use `--full` for exact output.

## Execution and hooks

`keel run` requires `--`. Subsequent arguments belong to the child, including another `--`, `-C` or `--json`. Keel starts it once in the current working directory. A Keel `-C` before `--` selects the metadata root while the child stays in the caller's directory.

```mermaid
flowchart TD
    A[Shell input] --> B[Opt-in hook or plugin]
    B -->|No proposal| C[Original request stays with host]
    B -->|Eligible segments| D[Host receives rewritten input]
    D -->|Host runs wrapper| E[keel run]
    D -->|Host runs display pipeline| K[keel compact reads selected text]
    K --> L[Display selected text and record one completion]
    F[Manual argv] --> E
    E -->|Bypass| G[Inherit handles]
    E -->|Filter| H[Drain stdout and stderr independently]
    H --> I[Display each stream and record one completion]
    I --> J[Return child status]
```

- `keel compact init` or `keel hook install --host <host> --compact` opts into the [six host integrations](./compact-hooks.md). The shared `keel rewrite` engine checks a blacklist, including interactive and machine-output forms. It can wrap individual segments in a chain. A proposal only changes shell input. The runner separately decides whether to filter the resulting argv and output.
- `run --full` and global `--json` on `run` force inheritance. Plain `run` also inherits when either output is redirected. `--compact` permits capture in that case and enables a generic fallback for unfamiliar commands without recognized machine flags.
- Recognized families still have argument and terminal checks. For example, terminal Git diff, log and show need `git --no-pager …`. Recognized operations tables and service logs require captured output. A rewrite can therefore run with unchanged streams.
- Filtering inherits stdin and drains stdout and stderr concurrently. Output may arrive after the child exits. The two streams stay separate and their original interleaving is lost. A display or storage problem never causes a retry. On Unix, inherited commands use `exec`. Filtered commands forward signals and stay in the foreground group when stdin is a terminal.

### Windows execution

Windows resolves explicit paths or searches `PATH` in directory order using `PATHEXT` entries for `.exe`, `.com`, `.cmd` and `.bat`. Native executables run directly. For recognized npm, npx, pnpm, yarn, tsc, eslint and vitest shims, Keel looks for a script entry point and launches it with a neighboring `node.exe` or a Node executable on `PATH`.

Other batch files use `COMSPEC` (default `cmd.exe`) with `/e:on /v:off /d /s /c` and quoted arguments. Batch arguments containing NUL or a line break are rejected. **Filtered** children run in a kill-on-close Windows Job Object. The inherited path uses normal Windows process handles.

## Whole-output filters

Each eligible stream of up to **8 MiB** is buffered independently. Compact strips supported ANSI formatting, collapses carriage-return progress and applies the built-in filter. A replacement must be nonempty and shorter in UTF-8 bytes and Unicode scalar values. If a lossy reduction could trigger a recovery hint, Compact also reserves the cost of that hint before choosing the display. Failed commands can still produce a recovery hint even when the original fits.

| Input | Typical display |
| --- | --- |
| Git status, diff, show, log and action output | Grouped paths, limited diff context, shorter history and progress summaries |
| Search and files | Up to 30 ordinary matches, six per file, with priority for diagnostics. Directory grouping for `rg --files`, `git ls-files`, `fd` and `eza` |
| Builds, tests and lint | Summaries of routine output from Rust, JS/TS, Python, Go, .NET, Java, Swift, Deno, PHPUnit and C/C++ tools, with priority for recognized diagnostics, totals and execution or skip markers |
| DevOps and CI | Compact Docker, Compose and Podman output, Kubernetes, OpenShift and Helm tables, service logs and GitHub or GitLab CLI output |
| Generic text | Repeated and blank line folding, line clipping and head/tail selection. Similar diagnostic signatures can share a `(+N similar)` count. |
| Large JSON | Explicit `--format json` can sample nested arrays, limit fields and clip long strings while retaining recognized diagnostic entries. |

Recognition is heuristic. Check execution evidence in the original when needed. Streams exceeding 8 MiB switch to bounded 256 KiB blocks. Whole-text pipeline formats such as `file-read`, `file-table` and `numbered-source` forward oversized streams intact because their filters need the complete input.

### Stdin and machine data

Use `keel compact --format <name>` with `cargo-test`, `cargo-build` (aliases `cargo-check` and `cargo-clippy`), `developer`, `git-status`, `git-diff`, `git-log`, `pytest`, `node-test`, `rg`, `file-read`, `file-list`, `file-table`, `select-string`, `numbered-source`, `ops-table`, `gh-view`, `gh-source`, `json` or `log`. Both `generic` and unknown stdin formats copy bytes unchanged without recording. The generic fallback for commands requires `run --compact`.

The [display pipeline hook](./compact-hooks.md#display-pipelines) chooses a format from the original command. `file-read` handles selected lines, `file-list` groups paths and `file-table` keeps projected columns in order. `numbered-source` budgets each file and source range separately. `ops-table`, `gh-view` and `gh-source` record counts only. The captured text starts at the filter's stdin.

An initial JSON object or recognized array prefix normally bypasses filtering and measurement. Use `--format json` to explicitly request a sampled human view. The sampler retains recognized diagnostics and source coordinates.

NUL, invalid UTF-8, unsupported terminal controls and possible prompts can cause passthrough. If one pipe bypasses, a still-buffered companion is also forwarded unchanged and no completion is recorded for the pair. Data already displayed cannot be replayed.

## What is measured

A completion records character counts across both streams. In a marked repository the CLI can save [compressed originals](./compact-storage.md). Recognized operations and inventory views record counts only. Use `keel output show <id> --full` to recover eligible originals.

## Integration

`run` returns the child status plus an optional `Completion`. `filter` returns an optional `Completion` for stdin. The CLI records it before returning. `filters::compress` receives the command hint for display selection only.

[Verification](./compact-verify.md) uses its own bounded streaming reducer before tail trimming. Each measured gate records once in its own repository. Send original bytes from each pipe to separate `Reducer` instances and call `finish` once with the actual status.

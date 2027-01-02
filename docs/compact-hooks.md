# Optional shell compaction

`keel compact init` installs shell rewriting for six hosts without a configuration file. Start with a preview. The host must be able to find a trusted `keel` on its `PATH`. Neither `keel init` nor `keel update` installs hooks. Prompt and session reminders are independent.

## Preview and manage

```text
keel compact init [--global|--local] [--host <list|all>] [--dry-run] [--status] [--uninstall] [--replace-rtk]
```

**Default scope is global.** With no host selector Keel detects user settings directories, even for status or removal. Explicit host names select those targets regardless of detection. Use one comma-separated list without spaces, or `all` by itself. `--local` selects a marked repository for installation or removal and defaults to **all six** hosts. Review changes before sharing project settings.

```sh
keel compact init --dry-run
keel compact init --host claude,codex
keel compact init --host claude,codex --status --json
keel compact init --host claude,codex --uninstall --dry-run
keel compact init --local --host opencode,cursor,gemini --dry-run
```

Omit `--dry-run` to apply a reviewed plan. Keep the same scope and host selection when checking or removing it. `--status` and `--uninstall` are mutually exclusive. Only installation accepts `--replace-rtk`. If detection finds nothing, Keel reports a note and writes nothing. Review `notes` and `skipped` as well as created or updated files. During a preview, `installed` describes the current file.

| Host selector | Global target | Repository target | Registration |
| --- | --- | --- | --- |
| Claude Code `claude` | `~/.claude/settings.json` | `.claude/settings.json` | `PreToolUse` for Bash and PowerShell by default |
| Codex `codex` | `~/.codex/hooks.json` | `.codex/hooks.json` | `PreToolUse` with matcher `^Bash$` |
| Antigravity `antigravity` or `agy` | `~/.gemini/config/hooks.json` | `.agents/hooks.json` | `keel-compact`, `PreToolUse` for `run_command` |
| OpenCode `opencode` | `~/.config/opencode/plugins/keel-compact.ts` | `.opencode/plugins/keel-compact.ts` | Managed TypeScript plugin for V1 and V2 |
| Cursor `cursor` | `~/.cursor/hooks.json` | `.cursor/hooks.json` | Version 1, `beforeShellExecution` |
| Gemini CLI `gemini` | `~/.gemini/settings.json` | `.gemini/settings.json` | `BeforeTool` for `run_shell_command` |

Global detection looks for the Claude or Codex settings directory, `~/.gemini/config` or `~/.gemini/antigravity` for Antigravity, `~/.config/opencode` or `~/.local/share/opencode` for OpenCode, `~/.cursor` for Cursor, and `~/.gemini/settings.json` or `~/.gemini/tmp` for Gemini CLI. Global `compact init` also recognizes redirected Claude and Codex directories and targets `$CLAUDE_CONFIG_DIR/settings.json` and `$CODEX_HOME/hooks.json` when set. Use absolute local directories.

### Manage a single registration

`keel hook` defaults to **repository** settings. Add `--global` for home settings. For redirected Claude or Codex directories use `keel compact init`, since global `hook` edits reject nonstandard paths. The following commands illustrate the lifecycle for a project without a global Codex registration.

```sh
keel hook install --host codex --compact --dry-run
keel hook install --host codex --compact
keel hook status --host codex --compact
keel hook uninstall --host codex --compact
```

`--host` is an alias for `--target`. Compact install and uninstall also accept comma-separated names or `all`. Status accepts one target or `all` (default). Choose one scope per host. Keel rejects conflicting Codex or Antigravity Compact registrations across scopes.

### Claude Desktop Code

`--host claude-desktop-code` is an alias for `claude`. Local Code sessions share the same settings. Both installers now register Bash and PowerShell by default. The compatibility flag `--powershell` is accepted only for `hook install` with `--compact` and a single Claude target. Omitting it no longer requests Bash alone. Status can still identify an existing Bash-only registration. See [Desktop setup](./claude-desktop.md) for the separate Chat and Cowork integration.

### Check and repair several hosts

```sh
keel doctor --global
keel doctor --global --probe --json
keel hook install --global --host codex,claude,antigravity --compact --with-reminder --dry-run
```

`--with-reminder` adds reminder management to `hook install` or `hook uninstall` with `--compact`. The example selects three hosts and two registrations per host. OpenCode only supports Compact. Combined edits are preflighted before writing. Check status again after a write failure.

Registration, a saved trust record and an MCP tool listing are separate from actual shell execution. `--probe` lists tools on supported local Magpie routes without calling them. Review the exact hook in the host, reload if needed and check policies for both the original and wrapped commands. Avoid blanket approval of `keel run`. Neither installer grants trust or changes approval settings.

## RTK coexistence and rollback

Do not stack automatic rewriters. When Keel detects a competing RTK registration, `compact init` skips the affected host and reports why. A direct `hook install --compact` reports a conflict as an error. Inspect both user and project settings, including Claude's `.claude/settings.local.json`, Codex's corresponding `config.toml` and independent plugins. Global installation checks the current project, so other projects may still have conflicts.

```sh
keel compact init --host claude --replace-rtk --dry-run
keel compact init --host claude --replace-rtk
```

Only explicit `--replace-rtk` removes recognized competing entries in the selected JSON file. Preview lists the backup path without writing. Before applying changes Keel verifies a byte-for-byte sibling backup with suffix `.pre-keel-rtk.bak`, reuses an identical backup and refuses to overwrite a different one. It leaves unrelated hooks intact. Conflicts remaining in shared commands, other scopes, TOML or foreign plugins must be resolved separately.

OpenCode checks for `rtk.ts`, `rtk.js` and `rtk-v2.ts` beside the plugin in both scopes. Keel refuses to replace or uninstall a file at its target path unless its first line is `// keel-compact-plugin:v5`. To roll back, uninstall the Keel registration in its scope, compare the backup with current settings and restore the intended RTK entries. Uninstall does not automatically restore RTK.

## What is rewritten

`keel rewrite` proposes text offline without running the shell command. Quote the entire command as one argument, since multiple arguments are joined with spaces. For exact shell spelling use `--stdin` instead. It reads up to 64 KiB of UTF-8 and strips final CR/LF. Oversized or invalid input yields no proposal.

```sh
keel rewrite 'cd app && ENV=VAL cargo test 2>&1 || git status'
keel rewrite '$env:CI=1; Set-Location app; npm test'
keel --json rewrite 'git status --porcelain'
```

With default settings the first two print the following lines. The third reports `{"command":null,"outcome":"passthrough"}`.

```text
cd app && ENV=VAL keel run --compact -- cargo test 2>&1 || keel run --compact -- git status
$env:CI=1; Set-Location app; keel run --compact -- npm test
```

The lexical engine inserts `keel run --compact --` before eligible programs. It preserves spelling, quoting, assignments, directory changes, `&&`, `;`, `||` and `2>&1`. PowerShell environment assignments and recognized cmdlets stay in the shell. This is a blacklist, so even unfamiliar executables can be wrapped.

Keel leaves calculated properties, hashtables and arbitrary script blocks to the shell. The display filter recognizes a single literal comparison in `Where-Object`. On Windows, bare `cat`, `ls` and `dir` stay in the shell so PowerShell can resolve its aliases. An explicit executable name such as `ls.exe` or an executable path remains eligible for rewriting.

- **Passthrough** skips recognized interactive programs, watch or follow modes, existing `keel` and `rtk` wrappers, machine flags such as `--json` and `--porcelain`, output redirected to files and data-processing pipelines. Other segments can still change. Unsupported syntax can suppress the entire rewrite. Use `--full` for exact data.
- **Denied** suppresses the whole proposal for recognized destructive forms such as `git reset --hard` or a matching host deny rule, including a deny on the wrapper. Neither outcome blocks the original host request. Plain CLI output is empty for both. Global `--json` distinguishes `rewritten`, `passthrough` and `denied`.
- **Host policy** stays with the host. JSON adapters pass applicable explicit `permissions.deny` patterns into the engine. The standalone CLI and the OpenCode plugin receive no host deny list. Their output cannot establish permission.

### Display pipelines

Keel can append a stdin filter to a recognized display pipeline. The shell runs the original stages once. For example, `Select-Object -First 12` counts the original lines before Compact groups file names. If Keel saves an output ID, `keel output show <id> --full` recovers the text that reached the filter after selection.

- `Get-Content` supports literal paths, including comma-separated files, `-First`, `-Last` and `-Raw` followed directly by `Out-String`. A scoped final stage sends UTF-8 text to Keel and preserves the upstream native exit code.
- PowerShell can select rows with `Select-Object`, filter a literal with `Where-Object`, search with `Select-String` and sort with `Sort-Object`. The recognizer checks aliases such as `gc`, `gci`, `sls`, `select` and `where` against deny rules. Explicit Bash executors skip PowerShell suffixes. On Windows the Codex Bash adapter requires an explicit cmdlet to infer PowerShell when shell metadata is missing.
- `Get-ChildItem` keeps file tables distinct from name and path lists. Local `Get-Process` and selected `Get-CimInstance Win32_Process` fields use the counts-only table view. The latter accepts simple equality tests on process names or IDs with an optional `OR`.
- `rg` supports human-readable column numbers, statistics, PCRE2, depth and width limits, and ignore options. A second `rg` can filter `rg --files` before a PowerShell display stage. A terminal `rg` keeps its own exit status. `git grep` recognizes numbered hits with `HEAD` and commit prefixes.
- Finite builds and tests can end in a display stage. For recognized producers such as `cargo test`, the shell may merge stderr using `2>&1` immediately before a PowerShell pipeline. `gh run view --log-failed`, pull request and issue views, and selected raw `gh api` GET requests use counts-only filters.
- Supported search and Git views can end with `head`, non-following `tail` or `cat`. In Windows shells, use `cat.exe` for the external program. Bare `cat` stays with PowerShell.
- `git diff --numstat -- backend | Out-String` can fold repeated directory prefixes while keeping the two count columns. Bare `--numstat` and NUL-delimited output stay untouched.

On Windows PowerShell 5.1, Keel prevents the shell from adding a UTF-8 BOM when it starts the final filter and restores the console input encoding afterward. Recovery starts with the text selected by the shell. Earlier native-to-native pipeline stages can lose non-ASCII characters under PowerShell 5.1's default ASCII encoding.

Preview the proposal in PowerShell with the whole command in quotes.

```powershell
keel rewrite 'rg -n "handler|dispatch" src | Select-Object -First 12'
keel rewrite 'git diff --unified=2 --no-ext-diff -- src | Out-String'
keel rewrite 'Get-Content -LiteralPath src/main.rs | Select-Object -Skip 20 -First 80'
keel rewrite 'Get-ChildItem src -File | Sort-Object Length -Descending | Select-Object -First 15 Name,Length'
keel rewrite 'cargo test --locked 2>&1 | Select-Object -Last 100'
keel rewrite 'rg --files src | rg compact | Select-Object -First 30'
```

For batch source inspection, the hook recognizes specific read-only Python and Node.js templates in a single-quoted PowerShell here-string. The script prints a file header and numbered lines. The hook validates the complete template, including the interpreter and final `Out-String`. It leaves other scripts to the host.

```powershell
@'
from pathlib import Path
for name in ["src/main.rs", "src/cli.rs"]:
    lines = Path(name).read_text(encoding="utf8").splitlines()
    print(name)
    for i, line in enumerate(lines, 1): print(i, line)
'@ | python - | Out-String -Width 300
```

The display keeps each file header, the original numbering, recognized declarations and diagnostic evidence. Use `keel output show <id> --file src/cli.rs --lines 90:110` for retained rows in that range.

### Host responses

The five JSON registrations call `keel hook emit --host <host> --compact`. The read-only handler has a 1 s work budget, accepts up to 64 KiB of input and emits a proposal smaller than 16 KiB. Codex and Antigravity also require a matching installation in a single scope. It exits 0 with `{}` on timeout, malformed input, detected conflicts or no rewrite. An accepted wrapper still needs a working executable. Keel never answers `PermissionRequest` or sends a standalone allow.

| Host | Input and response on a match |
| --- | --- |
| Claude Code and Codex | `PreToolUse` returns `hookSpecificOutput.permissionDecision: "allow"` only with the exact `updatedInput` rewrite. Claude accepts `Bash` and `PowerShell`. The Codex handler also understands `exec_command` and `shell` payloads, including `cmd` for `exec_command`. The installed Codex matcher targets Bash. |
| Antigravity | Changes only `overwrite.CommandLine` for `run_command`. Daemon and sandbox-bypass requests pass through. |
| Cursor | Accepts a flat or nested command. The handler also accepts `preToolUse` for `Shell` or `Bash`. Only `beforeShellExecution` is registered. The response pairs `permission: "allow"` with `updated_input.command`. |
| Gemini CLI | Accepts `run_shell_command` or `shell` and pairs `decision: "allow"` with updated `hookSpecificOutput.tool_input`. |
| OpenCode | One plugin exposes V1 `server()` with `tool.execute.before` and V2 `setup()` with `execute.before`. For `bash` or `shell` it calls `keel rewrite --stdin` with a 250 ms timeout. It checks the original command and inserted wrapper or exact filter suffix. Multiline proposals must use the numbered source template. |

## Operations and CI

Try finite human-readable queries such as `docker compose ps`, `kubectl get pods -A`, `helm list -A`, `journalctl -u api -n 50 --no-pager` and `gh run list --limit 10`. The [runner](./compact-engine.md) classifies output independently of shell rewriting. Recognized operations tables and logs bypass filtering when both output streams are terminals. In capture mode they record counts only.

Other commands can use the generic filter and save compressed originals. The hook stays offline. After execution, the runner can [report aggregate counts](./compact-storage.md#automatic-and-manual-sync) to trusted services.

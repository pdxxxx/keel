# Optional shell compaction

**Off by default, independently for Claude Code and Codex.** This is separate from prompt and session reminders. `keel init`, `keel update` and ordinary `keel hook install --target …` never enable it. Use it only with a trusted `keel` on the host's `PATH` that supports both the selected hook and `keel run --compact -- …`, and with normal, unaliased Git and Cargo executables.

| Host | Behavior |
| --- | --- |
| [Claude Code `PreToolUse`](https://code.claude.com/docs/en/hooks#pretooluse) | `updatedInput` alone leaves the permission check to Claude Code **on the updated command**. Keel never returns a permission decision. A fresh prompt for the wrapper is possible. |
| [Codex `PreToolUse`](https://developers.openai.com/codex/hooks#pretooluse) | Only a matching rewrite includes the required `permissionDecision: "allow"` together with `updatedInput`. Keel never emits a standalone allow, answers `PermissionRequest`, trusts hooks or changes approval settings. |
| Other hosts or tool names | No compact rewrite. Existing reminder support is unchanged. |

## Preview and manage

From a marked repository (`.keel/config.yaml` or `.git`):

```sh
keel hook install --host codex --compact --dry-run
keel hook install --host codex --compact
keel hook status --host codex --compact
keel hook uninstall --host codex --compact

keel hook status --host claude --compact
keel hook install --host claude --compact --dry-run
keel hook install --host claude --compact
keel hook uninstall --host claude --compact --dry-run
keel hook uninstall --host claude --compact
```

Project settings are `.codex/hooks.json` or `.claude/settings.json`. Add `--global` consistently to target the same path under your home directory. Choose one scope for Codex. Project settings can affect collaborators; do not commit a shared opt-in without their agreement. Redirected `CODEX_HOME` and `CLAUDE_CONFIG_DIR` are checked for conflicts but are not global edit targets. `--target` is an alias for the same selector. No `all` compact install or uninstall is available. `status --compact` lists supported hosts only. `installed` describes the selected file, not a live host or a guarantee that an input will be rewritten. A preview shows planned file changes and the pre-edit registration state.

In Codex, inspect `/hooks` and review the exact registration before trusting it. Reload the host as needed. A registration can be present but untrusted or disabled. Review command policies for **both** the original and wrapped commands before opting in. If they should not differ, keep using explicit commands. Do not add a blanket allow for `keel run`.

The normal reminder and its uninstall remain independent. Repository ablation removes both project registrations in the existing verified snapshot transaction; restore retains conflict checks. Trellis cleanup keeps both Keel registrations. Neither operation manages global registrations. If `CLAUDE_CONFIG_DIR` points to the project's `.claude` directory, its `settings.json` is user-owned. Project edits refuse it, ablation and migration exclude it, and restore or rollback will refuse a snapshot that would overwrite or recreate it, even with `--force`. Return to the original settings scope before retrying a restore.

## RTK coexistence and rollback

1. **Keep RTK:** do nothing to it. Use ordinary Keel reminders or invoke the Keel runner manually. Do not stack automatic shell rewriters. Keel neither invokes RTK nor edits or removes its registrations.
2. **Check the active scopes:** inspect `/hooks`, including plugins and managed or command-line overrides. For [Claude](https://code.claude.com/docs/en/settings#settings-files), Keel checks project `.claude/settings.json`, `.claude/settings.local.json` and the effective user `settings.json`. For Codex it checks project and user `hooks.json` for RTK shell hooks and conservatively checks the corresponding `config.toml` for both `PreToolUse` and RTK markers. A conflict refuses installation (including previews) without writes. It can also suppress a rewrite after installation. `--global` checks the current project, not every project on the machine.
3. **Switch deliberately:** only if authorized, save the prior settings and use RTK's own management process to disable its competing rewrite in the relevant scopes. Reload the host and verify RTK is inactive before previewing and installing Keel. Never bypass a permission prompt, add broad allow rules or change sandbox policy to enable this feature.
4. **Roll back:** uninstall only `--compact` in the scope where it was installed. Check both local and global status, then restore the previous RTK registration using its own management process and reload the host. Uninstall does not require first disabling a newly detected RTK hook.

Detection is conservative, not a shell interpreter. A reference to RTK may cause a refusal. Arbitrarily renamed scripts, external plugins, managed and session settings, shell functions, aliases and `PATH` substitutions cannot all be inferred from these files. Leave the feature off if resolution or permission equivalence is uncertain. A rule for `git` need not match `keel run …`.

## What is rewritten

```mermaid
flowchart LR
    Host[Bash tool request] --> Hook[Keel compact hook]
    Hook -->|unsupported, conflict or uncertainty| Original[No change]
    Hook -->|Claude| Updated[updatedInput only]
    Hook -->|Codex| Paired[updatedInput + PreToolUse allow]
    Original --> Check[Host permission checks]
    Updated --> Check
    Paired --> Check
```

The registration uses `^Bash$` and `keel hook emit --host codex --compact` or its `--host claude` equivalent. Only a `PreToolUse` request for `Bash` is considered. Claude retains its original exact allowlist:

- `git status`
- `cargo test`, `cargo build` or `cargo check`, optionally followed by **one** of `--locked`, `--workspace`, `--all-targets`.

Codex additionally validates command-specific arguments. Examples, not unrestricted prefixes:

| Area | Accepted examples |
| --- | --- |
| Git | `git diff --cached -- src`, `git --no-pager log -n 12`, `git show HEAD`, `git grep -n needle src` |
| Rust | `cargo test --locked -p api --test login -- --test-threads=1`, `cargo check --workspace -j 2`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all --check` |
| Python | `python -m pytest -q tests/test_api.py::test_ok`, `pytest -vv -k token`, `python -m unittest discover -v`, `ruff check src`, `ruff format --check src`, `mypy src` |
| JavaScript | `node --test npm/test.mjs`, `bun test`, `deno test`; on Unix only, `npm`, `pnpm` and `yarn` with `test` or `run build`, `run lint`, `run test`, `run typecheck` |
| Go and .NET | `go test -v ./...`, `go vet ./...`, `go build ./...`, `dotnet build App.sln --no-restore`, `dotnet test -c Release --no-build` |
| Search | `rg -n token src`, `rg -n 'read\|write' -g '*.rs' src` |

Use trusted repositories: even ordinary builds and tests may run project code. Windows package-manager scripts are not native executables; Keel does not insert `cmd /c` or a PowerShell interpreter. The command must use single ASCII spaces, simple relative paths and supported options (at most 48 words and 2048 bytes). No shell expansion or general quoting; only simple quoted search patterns and globs are recognized. Extra tool families use the `log` storage bucket and reduce repeats and recognized test progress, not arbitrary source lines. A small result may be unchanged.

For example, `cargo test --locked` becomes `keel run --compact -- cargo test --locked`. The explicit capture flag matters when the host pipes stdout. The host, not the hook, decides whether to run it. To deliberately request the original output, use `keel run --full -- cargo test --locked`. No wrapper is rewritten twice.

```json
{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"command":"keel run --compact -- git status","description":"Inspect changes","timeout":30000}}}
```

**Claude:** requires `permission_mode: "default"`. Supported `description`, `timeout` (1–600000 ms), `run_in_background: false` and `dangerouslyDisableSandbox: false` fields survive intact. Shell permission rules, configured sandbox policies and disabled hooks cause a no-op.

**Codex CLI 0.180.0:** [`exec_command` reports `Bash`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/tools/handlers/unified_exec/exec_command.rs#L415-L463) even when the shell is PowerShell. Only the host's `{ "command": "..." }` input is accepted. Keel requires a single detected registration, Codex event metadata and a matching process and command directory. Remote targets, recorded reviews and literal `PowerShell` tool names pass through. The [host reports](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/hook_runtime.rs#L1128-L1136) `default` or `bypassPermissions` (approval policy `never`); Keel reads but never sets this mode. Only the command changes. The [parser](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/hooks/src/engine/output_parser.rs#L162-L184) treats the pair as an input change, not a `PermissionRequest` response.

```json
{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"command":"keel run --compact -- git status"}}}
```

Both handlers leave unknown fields, active background or sandbox overrides, other permission modes, interactive or machine-output flags, other commands, wrappers, privilege prefixes, assignments, quotes, escapes, substitutions, pipes, chains and redirects unchanged.

Dispatch is read-only: no subprocesses, network client, logs, history or sync. It uses `CLAUDE_PROJECT_DIR` or the process working directory for project checks, never paths from stdin. Limits: one complete JSON object through EOF within a 250 ms work budget, 64 KiB stdin, 512 KiB per settings file and 16 KiB response. Invalid or duplicate-key JSON, unavailable settings, timeout or uncertainty yield `{}` and exit 0. This fail-open behavior applies to the **hook**, not to a missing or incompatible runner after the host accepts a rewrite.

With or without a hook, request `keel run --compact -- cargo test --locked` explicitly for human-readable captured output. Use `keel run --full -- cargo test --locked` to inherit the streams. By default the runner saves eligible output locally as plain text, including secrets. Use [`keel output list`](./compact-storage.md) to find new IDs without rerunning. Set `KEEL_COMPACT_STORAGE=counts` or `off` in the host environment before handling sensitive output.

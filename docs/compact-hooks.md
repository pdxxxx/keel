# Optional shell compaction

**Claude Code Bash only.** This is separate from prompt and session reminders. `keel init`, `keel update` and ordinary `keel hook install --target …` never enable it. Use it only with a trusted `keel` on the host's `PATH` that supports `keel run --compact -- …`, and with normal, unaliased Git and Cargo executables.

| Host | Behavior |
| --- | --- |
| [Claude Code `PreToolUse`](https://code.claude.com/docs/en/hooks#pretooluse) | `updatedInput` alone leaves the permission check to Claude Code **on the updated command**. Keel never returns a permission decision. A fresh prompt for the wrapper is possible. |
| [Codex `PreToolUse`](https://developers.openai.com/codex/hooks#pretooluse) | The documented rewrite requires `permissionDecision: "allow"`. Keel will not grant it. Compact management reports unsupported, writes nothing, and compact dispatch returns `{}` for Bash and PowerShell. Use the runner explicitly instead. |
| Other hosts and PowerShell | No compact registration. Existing reminder support is unchanged. |

## Preview and manage

From a marked repository (`.keel/config.yaml` or `.git`):

```sh
keel hook status --host claude --compact
keel hook install --host claude --compact --dry-run
keel hook install --host claude --compact
keel hook uninstall --host claude --compact --dry-run
keel hook uninstall --host claude --compact
```

Use `--global` consistently to target `~/.claude/settings.json` instead of the project's `.claude/settings.json`. Project settings can affect collaborators; do not commit a shared opt-in without their agreement. A redirected `CLAUDE_CONFIG_DIR` is checked for conflicts but is not a global edit target. `--target` is an alias for the same selector. No `all` compact install or uninstall is available. `status --compact` lists supported hosts only. `installed` describes the selected file, not a live host or a guarantee that an input will be rewritten. Check `notes` and both scopes. A preview shows planned file changes and the pre-edit registration state.

The normal reminder and its uninstall remain independent. Repository ablation removes both project registrations in the existing verified snapshot transaction; restore retains conflict checks. Trellis cleanup keeps both Keel registrations. Neither operation manages global registrations. If `CLAUDE_CONFIG_DIR` points to the project's `.claude` directory, its `settings.json` is user-owned. Project edits refuse it, ablation and migration exclude it, and restore or rollback will refuse a snapshot that would overwrite or recreate it, even with `--force`. Return to the original settings scope before retrying a restore.

## RTK coexistence and rollback

1. **Keep RTK:** do nothing to it. Use ordinary Keel reminders or invoke the Keel runner manually. Do not stack automatic shell rewriters. Keel neither invokes RTK nor edits or removes its registrations.
2. **Check the active scopes:** inspect Claude's `/hooks` and [settings sources](https://code.claude.com/docs/en/settings#settings-files), including plugins and managed or command-line overrides. Keel checks project `.claude/settings.json`, `.claude/settings.local.json` and the effective user `settings.json` for RTK markers in Bash-capable `PreToolUse` groups or enabled RTK plugins. A conflict refuses installation (including previews) without writes. It can also suppress a rewrite after installation. `--global` checks the current project, not every project on the machine.
3. **Switch deliberately:** only if authorized, save the prior settings and use RTK's own management process to disable its competing rewrite in the relevant scopes. Reload Claude Code and verify RTK is inactive before previewing and installing Keel. Never bypass a permission prompt, add broad allow rules or change sandbox policy to enable this feature.
4. **Roll back:** uninstall only `--compact` in the scope where it was installed. Check both local and global status, then restore the previous RTK registration using its own management process and reload the host. Uninstall does not require first disabling a newly detected RTK hook.

Detection is conservative, not a shell interpreter. A reference to RTK may cause a refusal. Arbitrarily renamed scripts, external plugins, managed and session settings, shell functions, aliases and `PATH` substitutions cannot all be inferred from these files. Leave the feature off if resolution or permission equivalence is uncertain. A rule for `git` need not match `keel run …`.

## What is rewritten

```mermaid
flowchart LR
    Host[Claude Code Bash request] --> Hook[Keel compact hook]
    Hook -->|unsupported, conflict or uncertainty| Original[No change]
    Hook -->|validated simple argv| Updated[updatedInput only]
    Original --> Check[Host permission checks]
    Updated --> Check
```

The registration uses `^Bash$` and `keel hook emit --host claude --compact`. Only a `PreToolUse` request for `Bash` with explicit `permission_mode: "default"` is considered. The allowlist is exact, lowercase, with one ASCII space between words:

- `git status`
- `cargo test`, `cargo build` or `cargo check`, optionally followed by **one** of `--locked`, `--workspace`, `--all-targets`.

For example, `cargo test --locked` becomes `keel run --compact -- cargo test --locked`. The explicit capture flag matters when the host pipes stdout. The host, not the hook, decides whether to run it. To deliberately request the original output, use `keel run --full -- cargo test --locked`. No wrapper is rewritten twice.

```json
{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"command":"keel run --compact -- git status","description":"Inspect changes","timeout":30000}}}
```

Supported `description`, `timeout` (1–600000 ms), `run_in_background: false` and `dangerouslyDisableSandbox: false` fields survive intact. Unknown input fields, active background or sandbox overrides, other permission modes, shell permission rules, configured sandbox policies and disabled hooks cause a no-op. So do interactive or machine-output flags, other commands, wrappers, privilege prefixes, assignments, quotes, escapes, substitutions, pipes, chains and redirects.

Dispatch is read-only: no subprocesses, network client, logs, history or sync. It uses `CLAUDE_PROJECT_DIR` or the process working directory for project checks, never paths from stdin. Limits: one complete JSON object through EOF within a 250 ms work budget, 64 KiB stdin, 512 KiB per settings file and 16 KiB response. Invalid or duplicate-key JSON, unavailable settings, timeout or uncertainty yield `{}` and exit 0. This fail-open behavior applies to the **hook**, not to a missing or incompatible runner after the host accepts a rewrite.

In Codex, or without a hook, request `keel run --compact -- cargo test --locked` explicitly for human-readable captured output. Use `keel run --full -- cargo test --locked` to inherit the streams. By default the runner saves eligible output locally as plain text, including secrets. Use [`keel output list`](./compact-storage.md) to find new IDs without rerunning. Set `KEEL_COMPACT_STORAGE=counts` or `off` in the host environment before handling sensitive output.

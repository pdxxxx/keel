# Commands Reference

Global flags available on every command:

- `-C, --root <PATH>` — target repository or any directory inside it
- `--json` — print machine-readable reports; `run` inherits streams and `compact --format` remains a stdin filter

## `keel init`

```sh
keel init [-f | --force] [--reset-config] [--no-skills] [--no-detect] [--claude]
```

Creates `.keel/`, auto-detects verification scripts (`package.json`, `Cargo.toml`, `go.mod`, `pyproject.toml`), upserts the `AGENTS.md` managed block (with strict paired-marker checks), and installs 6 skills (`keel-align`, `keel-plan`, `keel-verify`, `keel-distill`, `keel-mem`, `keel-migrate`). Even with `--force`, an existing `.keel/config.yaml` is preserved unless `--reset-config` is passed.

Project instructions live in `keel.md`. The managed block in `AGENTS.md` and any existing `CLAUDE.md` contains a short `@keel.md` reference and asks hosts without automatic expansion to read the adjacent file. Use `--claude` to create a missing `CLAUDE.md`. Keel preserves surrounding text and line endings and refuses to overwrite an unmanaged `keel.md`.

## `keel update`

```sh
keel update [--dry-run] [--no-skills]
keel update --global --host codex|claude|antigravity [--dry-run]
```

Project update migrates old inline instructions to `keel.md`, refreshes the `AGENTS.md` block and any managed `CLAUDE.md` block, `.keel/rules/index.md`, and `.agents/skills/keel-*/SKILL.md`. It does not modify `.keel/config.yaml`, user rules or tasks.

Global update is separate. Select one host and omit `-C`. It writes user-level Keel and Compact guidance beside `~/.codex/AGENTS.md`, `~/.claude/CLAUDE.md` or `~/.gemini/GEMINI.md`. User references start at home (for example `@~/.codex/keel.md`), or explicitly name `CODEX_HOME` or `CLAUDE_CONFIG_DIR` when redirected. They never require a file in an Orca worktree. Only project entries use `@keel.md`; commit the project guide alongside its entry so new branches inherit both.

If Magpie owns an entry, Keel manages only the guide. Prepare it for each recipient, then replace just the old Keel section in Magpie Library. Use either the shared `magpieInstructions` or each host's `magpieHostInstructions` in its own extra instructions, not both. Preserve unrelated text. Start a new session to pick up the changes. This does not install hooks or change Compact's output reduction.

## `keel doctor`

```sh
keel doctor
```

Validates `.keel/` structure and `.keel/config.yaml`, checks managed markers in `AGENTS.md` and in `CLAUDE.md` when present, confirms `git` is on `PATH`, and runs `rules check --stale`. Malformed or overlapping markers cause a nonzero exit.

Repository hooks are optional. Doctor lists installed Keel reminders. It warns about linked settings and invalid JSON unrelated to Keel, such as a personal JSONC file. Invalid JSON containing `keel hook emit` or `keel-reminder` and malformed Keel registrations are errors. Hook installation, removal and `ablate` still refuse symbolic links and invalid JSON.

### Cross-repository workflows

The current repository stays the base. Use repeated `--repo <name|path>` to add targets without editing configuration, or `--linked` to add the directly configured repositories. You can combine them; canonical paths are de-duplicated. Paths supplied as repository selectors are relative to the base root unless absolute.

- Without `-C`, absolute paths in `keel rules match` are discovered independently and grouped into `projects[{root,rootFallback,targets,matched}]`. This works from a parent directory without its own repository. A single target keeps the existing `targets` and `matched` fields. With `-C`, paths outside that root are rejected. With a Git filter, `--linked` and repeated `--repo` collect each repository's Git changes separately.
- `keel task create --repo` adds repository references to the task metadata and a **Linked Repositories** section to its single canonical spec. `task list --linked` (or `--repo`) reports the owner repository and root. To read a task in another repository, use `task show sdk:<id>`, or select repositories and search for a unique ID; ambiguous IDs must be qualified.
- `keel verify --task <id>` reads the task in the base repository and adds the repositories from its metadata. Combine it with `--linked`, repeated `--repo`, and one Git filter. Every repository uses its own config and Git worktree. A multi-repo report includes `repos` and may include `skippedRepos`. Fail-fast and cancellation prevent later repositories from starting. Single-repo reports retain the original fields and add coverage information.
- `mem search` and `mem sessions` support `--scope linked` and repeated `--repo`. Linked selection includes the base; a session that opened elsewhere can still match through structured evidence of work in a selected repository. This does not change the default all-scope search.

## Compact commands

```sh
keel compact init --dry-run
keel compact init --local --host codex --status
keel rewrite 'cd app && npm test'
keel run --compact -- cargo test --locked
keel run --full -- cargo test --locked
keel compact --format cargo-test < tests.log
keel output list --json
keel output show <id> --lines 1:20
keel gain --project --daily --json
```

[`run`](../compact-engine.md) runs once in the current directory and inherits redirected streams by default. Use `--compact` for captured human-readable text and `--full` for pipelines. Windows supports `.cmd` and `.bat`. `compact --format` reads stdin. `keel rewrite` previews a change offline. The default 5.0.0 profile is `compact`, configurable in [`compact.toml`](../compact-profiles.md). `output list` returns retained metadata as a path-free JSON array with `--json`, newest first. `output show <id> --full` reads the saved transcript using a unique prefix of at least 8 lowercase hex characters.

The [local cache](../compact-storage.md) saves complete eligible output as plain text by default, including secrets. Files use ordinary OS permissions. The LRU transcript budget defaults to 256 MiB. Set `KEEL_COMPACT_STORAGE=counts` for measurements only or `off` to disable storage before sensitive work. For a trusted user-configured endpoint, registered projects automatically report aggregate counts (not transcripts) in the background. Disable it with `KEEL_COMPACT_AUTO_SYNC=off`. Use `keel gain --sync` for an immediate single-project upload, or add `--dry-run` to preview without sending.

## Claude Desktop

For Chat and local Cowork choose a native Desktop bundle or a single project-locked CLI entry. Local Code shares Claude Code settings. See [Claude Desktop](../claude-desktop.md) for paths, conflict checks and host testing.

```sh
keel desktop status [--probe] [--json]
keel -C <repo> desktop install --global [--dry-run] [--json]
keel desktop uninstall --global [--dry-run] [--json]
keel hook install --host claude-desktop-code --compact --with-reminder --global --powershell --dry-run
```

## `keel hook`

Run `keel doctor --global` for local integration diagnostics. Add `--probe` to check
the tool lists on configured local Magpie routes. Preview both registrations together:

```sh
keel hook install --global --host codex,claude,antigravity --compact --with-reminder --dry-run
```

Remove `--dry-run` to apply. A registered hook or saved trust record is not proof
that a running host accepts the rewritten command. See [host diagnostics](../compact-hooks.md#check-and-repair-several-hosts).

For [shell rewriting](../compact-hooks.md), `keel compact init` detects user installations of Claude Code, Codex, Antigravity, OpenCode, Cursor and Gemini CLI. `--local` defaults to all six project targets. Use `--host claude,codex` to narrow the selection, `--dry-run` to preview, `--status` to inspect and `--uninstall` to remove. Check RTK conflicts first. Only explicit `--replace-rtk` backs up and replaces competing JSON registrations.

Alternatively, preview project settings with `keel hook install --host codex --compact --dry-run`. Omit `--dry-run` to install. `keel hook` defaults to project settings and accepts `--global` for user settings. OpenCode uses a plugin for Compact only. Claude Code and Codex pair `PreToolUse` `allow` with an exact `updatedInput` rewrite only. Keel never answers `PermissionRequest`. Review host permissions.

A blacklist skips recognized interactive, streaming and machine-output forms. The runner separately classifies [operations and CI](../compact-hooks.md#operations-and-ci) queries such as `docker compose ps`, `kubectl get pods -A` and `gh run list --limit 10`. Recognized operations tables and logs default to counts only. Other commands can take the generic path and save plaintext.

The commands below manage reminders. `init` and `update` leave host settings alone. Preview a reminder with `keel hook install --target codex --dry-run --json`. Remove `--dry-run` to register it. The host needs `keel` on its PATH.

```sh
keel hook install --target <host|all> [--global] [--dry-run]
keel hook status [--target <host|all>] [--global]
keel hook uninstall --target <host|all> [--global] [--dry-run]
keel hook emit --host <host>
```

| Host | File | Event | Context field |
| --- | --- | --- | --- |
| `claude` | `.claude/settings.json` | `UserPromptSubmit` | `hookSpecificOutput.additionalContext` |
| `codex` | `.codex/hooks.json` | `UserPromptSubmit` | `hookSpecificOutput.additionalContext` |
| `gemini` | `.gemini/settings.json` | `BeforeAgent` | `hookSpecificOutput.additionalContext` |
| `antigravity` (`agy`) | `.agents/hooks.json`; globally `~/.gemini/config/hooks.json` | `SessionStart` | `injectSteps` |
| `cursor` | `.cursor/hooks.json` | `sessionStart` | `additional_context` |

For Codex, open `/hooks` to review and trust the exact command. `keel hook status` checks registration only. The Codex response includes `hookSpecificOutput.hookEventName` set to `UserPromptSubmit` so the host can attach the reminder to the turn. See the [Codex hooks reference](https://developers.openai.com/codex/hooks/).

Paths are relative to a marked repository unless you pass `--global` to select your home directory. Install and uninstall refuse symbolic links and preserve other settings and hooks, although JSON formatting can change. For reminders, `all` selects all five hosts. Status defaults to all and reports the file, command and granularity. Cursor and Antigravity receive context only at session start. The other three run per prompt.

The host invokes `emit` directly, without scripts. It uses a nonempty `cwd` from stdin, then the first nonempty path in `workspace_roots` (Cursor) or `workspacePaths` (Antigravity), then the working directory. It always exits 0, including on malformed input or Git failure. It never intercepts tools. Without `.keel/config.yaml` it skips task and Git reads.

Override these defaults in `.keel/config.yaml` or individual fields in `.keel/config.local.yaml`.

```yaml
hooks:
  reminder: true
  repoSignals: true
  gitTimeoutMs: 200
```

`reminder` controls communication guidance. `repoSignals` lists unresolved counts for the two newest open tasks with outstanding questions, ordered by descending task ID. `+N more` counts additional tasks. Question text stays private. Up to five invariant IDs can appear for changed files.

Set `gitTimeoutMs` to 0 to skip Git or to a positive deadline in milliseconds. A timeout kills the Git process group without affecting other reminders. If the final message is empty, all five hosts receive `{}`.

## `keel rules`

```sh
keel rules list
keel rules match [paths...] [--git | --staged | --base <ref>] [--linked] [--repo <name|path>]... [--no-global] [--body]
keel rules show <id>
keel rules add <id> --summary <text> [--severity invariant|guideline|adr] [--paths <glob...>] [-f]
keel rules check [--stale] [--strict]
```

`check --stale` flags path globs matching zero files in the repo, rules over 80 lines, and more than 5 global rules (`--strict` exits non-zero on warnings).

`rules match --body` (MCP `includeBody: true`) adds the trimmed rule text after the YAML frontmatter, including in multi-repository groups. Omit it to keep the existing compact summaries. `rules show <id>` always returns metadata and body for an exact ID; missing or ambiguous IDs fail.

Only active rules participate in `match` and `context`. Omitted `status` means active. To retire a decision without losing its history, add `status: superseded` and `supersededBy: new-rule-id`. The replacement must be active. Optional `verifiedBy: [test]` names existing local gates; it documents a relationship, not proof. Use `reviewedAt: YYYY-MM-DD` to prompt review after 365 days.

Unknown fields such as `path` instead of `paths` fail validation and matching. `--stale` also flags blank or template bodies and identical bodies. Supply `--body "Reason..."` when adding a rule. `index` is reserved, and updates preserve a pre-existing frontmatter rule in the template slot.

## `keel task`

```sh
keel task create <title> [--slug <slug>] [--repo <name|path>]...
keel task list [--all] [--status open|done] [--linked] [--repo <name|path>]...
keel task show <id|repo:id> [--linked] [--repo <name|path>]...
keel task done <id>
keel task reopen <id>
keel task archive <id>
keel task link <id> --repo <name|path> [--repo <name|path>]...
keel task unlink <id> --repo <name|path> [--repo <name|path>]...
```

`create` uses today's date in the ID. If the normalized slug already has a date prefix, that prefix is stripped before the body is shortened to 48 characters; a date-only slug falls back to `task`. `done` returns a `distillHint` with the next step for preserving a hard-won fix and up to three relevant Git hotspots when available. Archived tasks move to `.keel/tasks/archive/<id>/` and remain readable via `keel task show archive/<id>`.

`link` and `unlink` require at least one `--repo` selector. Link validates the target repository, respects the MCP root lock, and de-duplicates aliases and paths by canonical repository. Unlink accepts a saved alias or matching path even if the checkout is gone. Both update `meta.json` only, not the editable `spec.md`.

Task IDs preserve Unicode letters and numbers and reserve archived names. To move a task back into the active list, use `keel task reopen archive/<id>`. Status changes preserve extra metadata. For a resumable handoff, write:

```md
## Open Questions

- [ ] Which clients need the fallback?
- [x] Keep the existing endpoint

## Acceptance Criteria
- [ ] Schema check [gate:producer]
- [ ] SDK round trip [gate:sdk:contract]
- [x] Confirmed the sample with support in ticket 42
- [ ] Verify an installed client

## Handoff
Waiting for a Windows test machine.
```

`## Open Questions` (also `## 待决问题`) accepts `- [ ]`, `- [x]` and `- [X]`. Fenced examples and plain bullets are ignored. `task show` and `context --task` include `openQuestions` with `text` and `resolved` when present. Unresolved items add `openQuestionsHint` to `done` without blocking it or writing the hint to metadata.

`verify --task <id>` reports each marked gate's actual result; an unchecked manual item remains pending. A gate marker takes precedence over a checkbox. Unqualified gates refer to the primary repo. `--record` additionally writes the latest timestamped result to `keel-verification.json` in that task without command output or environment values. `task show` and `context --task` distinguish the current checklist from `lastVerification`. A saved run never passes a new run. `task done` changes status and reports outstanding review needs; it does not certify acceptance.

## `keel verify`

```sh
keel verify [--compact | --full | --failures-only] [--plan | --record] [-g | --gate <name...>] [--git] [--staged] [--base <ref>] [--fail-fast] [-j | --jobs <N|auto>] [--linked] [--repo <name|path>]... [--task <id>]
```

[Output modes](../compact-verify.md) measure each started gate once. `--full` keeps the usual tail; `--compact` selects evidence before tail trimming; `--failures-only` also suppresses routine successes. Without a mode the default tail is unchanged and nothing is recorded in Compact. Only retained gates have `outputId`.

Runs configured gates with bounded parallelism. Choose `-j, --jobs <N|auto>` on the CLI, or `verify.jobs` in `.keel/config.yaml`. The CLI overrides configuration. The default `auto` uses at most the number of available CPUs and selected gates; `--jobs 1` runs serially.

Set a gate's `serial: true` to run it alone as a barrier in configuration order. Gates sharing a `group` never overlap within the same invocation. `--fail-fast` stops launching new gates after a failure and cancels their running peers' process groups. Cancelled gates have `cancelled: true` and `passed: false`.

Reports keep gates in configuration order and include `jobs`, `wallMs`, and each gate's `startedAtMs`. Path filtering (`--git` / `--staged` / `--base`), per-gate `timeoutMs` (default 120s, terminates the process group, exit code 124), and `maxOutputChars` (default 16,000, keeps the tail) still apply.

`env` injects a per-gate map of string values into the process environment; names cannot be empty or contain `=` or NUL. `os` may list `windows`, `macos`, `linux`, or `unix` (`macos` and `linux`). A gate that does not match the platform is listed in `skipped` and does not count as a failure.

### Understand what ran

Run `keel verify --git --plan` to preview `selected`, `matchedFiles`, `skippedDetails` and `uncovered` without executing any gate. A plan returns `ready` and `plannedCoverage`, never `passed`. Remove `--plan` for the actual run.

- `passed` reports check outcomes and required obligations. Check `executed`, `coverage` (`none`, `partial`, `complete`) and `gaps` separately. A run with no applicable gates can still exit successfully. Missing optional checkouts and platform skips reduce coverage.
- `uncovered` lists selected paths with no selected path-specific local gate. A global gate still runs; this is not a code-coverage measurement.
- `--staged` selects by staged names but executes against the **working tree**. Its report includes `staged_filter_only`. `--base X` uses `X...HEAD` plus unstaged tracked changes. Explicit `--gate` names override Git filters and do not auto-expand into other repositories.
- `required: true` on a gate overrides path filtering. Excluding it or skipping its platform fails the check. A required repository participates automatically in ordinary verification and must supply a runnable gate. See [cross-repository contracts](./architecture#contracts).

## `keel hotspots`

```sh
keel hotspots [--commits <n>] [--limit <n>]
```

Ranks existing files by recent commit churn and bugfix/revert frequency (`score = fixTouches * 3 + touches`), aligned cleanly even in nested monorepos.

## `keel mem`

```sh
keel mem sources [--source <name>]
keel mem sessions [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--no-worktrees]
keel mem search <query> [--intent current|history] [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--exclude-session <ID>]... [--include-active] [--since <date|duration>] [--role <user|assistant|artifact>] [--per-session <N>] [--no-worktrees]
keel mem show <sessionId> [--limit <count> | --around <turn> [--before <N>] [--after <N>]]
```

Valid sources: `keel` (tasks and rules), `claude`, `codex`, `opencode`, `antigravity`, `gemini`, and `custom`. Unknown names are errors.

Linked `keel` and `custom` results include their owning repository's `root`. To read a hit or session, pass that value to `keel -C <root> mem show <sessionId>`. This also works for custom memory directories outside the repository and temporary `--repo` selections.

Search returns one best match per session. The default `--scope all` boosts every project match, including Keel and custom documents. Search skips search-command echoes and auto-excludes transcripts identified by `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, or `CODEX_THREAD_ID`. Repeat `--exclude-session <ID>` to match a full ID, an ID suffix, or part of a transcript filename stem; `--include-active` disables only the environment-based exclusion. `show` reads the original turns.

`mem search` and `mem sessions` include Git sibling worktrees for transcript attribution by default. This affects `project`, `linked`, and project boosting in `all`, without scanning sibling worktrees' Keel rule/task artifacts a second time. Use `--no-worktrees` (MCP `includeWorktrees: false`) to turn off the extension. Worktrees outside an MCP `--lock-root` are always excluded.

For current policy, `keel mem search "MCP root" --source keel --intent current` puts active rules first and superseded ones last. The default `history` keeps relevance order. Use `knowledge` to distinguish policy from task history. Each hit returns a one-based `turn`: `keel mem show <sessionId> --around 45` reads that turn with up to three on either side. Override with `--before` and `--after` (zero is allowed); `startTurn` identifies the first returned turn. Without `--around`, the first 30 turns are returned by default.

## `keel context`

```sh
keel context [--paths <files...>] [--task <id>] [--git | --staged | --base <ref>] [--linked] [--repo <name|path>]... [--no-body] [--sessions <N>] [--hotspots <N>]
```

Read-only startup summary: `openTasks`, `changedFiles`, `matchedRules`, `recentSessions`, and `hotspots`, plus `root` / `rootFallback` and any linked-repository skips or warnings. It defaults to working-tree changes and rule bodies; `--no-body` returns summaries. Recent sessions and hotspots each default to 5. Hotspots always describe the base repository. In linked mode `changedFiles` groups as `{root, files}`; `matchedRules` uses the same shape as `rules match`. A marked non-Git repository has empty Git-derived results. An unmarked directory returns a read fallback (`rootFallback: true`) with empty collections and no transcript scan.

`keel context --paths src/model.rs --task <id>` includes planned paths in rule matches and recommendations without calling them Git changes. Planned files rank first in hotspots; repeated fixes produce review candidates with related rules and gates. Overlap signals are prompts for review, not semantic findings. Open tasks with unchanged metadata for 14 days get a review hint.

## `keel migrate`

```sh
keel migrate scan
keel migrate plan
keel migrate cleanup [--dry-run] [--state-dir <dir>]
keel migrate rollback [--dry-run] [--force] [--state-dir <dir>]
```

Detects and safely retires conflicting legacy setups (Trellis across `.trellis/`, `AGENTS.md`, `CLAUDE.md`, `.agents/skills/trellis-*`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`; plus `.cursorrules`, Windsurf, Spec-Kit, BMAD) with SHA-256 external backup and conflict-safe rollback. Migration preserves Keel reminders in shared settings.

## `keel ablate` & `keel restore`

```sh
keel ablate [--dry-run] [--state-dir <dir>]
keel ablate status [--state-dir <dir>]
keel restore [--dry-run] [--force] [--state-dir <dir>]
```

Temporarily removes Keel surfaces into a SHA-256 verified external snapshot for A/B benchmarking and restores byte-for-byte. For `AGENTS.md` and `CLAUDE.md`, ablation removes only the Keel block and deletes the file if nothing remains. Repository hook files join the same snapshot. Only Keel entries are stripped. Restore checks all paths for conflicts before writing. Global registrations remain untouched.

## `keel mcp`

```sh
keel mcp [--root <path>] [--lock-root] [--memory-scope project|linked|all]
```

Starts the stdio JSON-RPC 2.0 MCP server exposing all 17 tools.

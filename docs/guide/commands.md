# Commands Reference

Global flags available on every command:

- `-C, --root <PATH>` — target repository or any directory inside it
- `--json` — print machine-readable JSON

## `keel init`

```sh
keel init [-f | --force] [--reset-config] [--no-skills] [--no-detect] [--claude]
```

Creates `.keel/`, auto-detects verification scripts (`package.json`, `Cargo.toml`, `go.mod`, `pyproject.toml`), upserts the `AGENTS.md` managed block (with strict paired-marker checks), and installs 5 skills (`keel-plan`, `keel-verify`, `keel-distill`, `keel-mem`, `keel-migrate`). Even with `--force`, an existing `.keel/config.yaml` is preserved unless `--reset-config` is passed.

An existing `CLAUDE.md` gets the same managed block, preserving its text and LF or CRLF line endings. Use `--claude` to create the file if it is missing.

## `keel update`

```sh
keel update [--dry-run] [--no-skills]
```

Refreshes Keel-managed guidance: the `AGENTS.md` block, the `CLAUDE.md` block if already present, `.keel/rules/index.md`, and `.agents/skills/keel-*/SKILL.md`. Never modifies `.keel/config.yaml`, user rules, or tasks.

## `keel doctor`

```sh
keel doctor
```

Validates `.keel/` structure and `.keel/config.yaml`, checks managed markers in `AGENTS.md` and in `CLAUDE.md` when present, confirms `git` is on `PATH`, and runs `rules check --stale`. Malformed or overlapping markers cause a nonzero exit.

### Cross-repository workflows

The current repository stays the base. Use repeated `--repo <name|path>` to add targets without editing configuration, or `--linked` to add the directly configured repositories. You can combine them; canonical paths are de-duplicated. Paths supplied as repository selectors are relative to the base root unless absolute.

- Without `-C`, absolute paths in `keel rules match` are discovered independently and grouped into `projects[{root,rootFallback,targets,matched}]`. This works from a parent directory without its own repository. A single target keeps the existing `targets` and `matched` fields. With `-C`, paths outside that root are rejected. With a Git filter, `--linked` and repeated `--repo` collect each repository's Git changes separately.
- `keel task create --repo` adds repository references to the task metadata and a **Linked Repositories** section to its single canonical spec. `task list --linked` (or `--repo`) reports the owner repository and root. To read a task in another repository, use `task show sdk:<id>`, or select repositories and search for a unique ID; ambiguous IDs must be qualified.
- `keel verify --task <id>` reads the task in the base repository and adds the repositories from its metadata. Combine it with `--linked`, repeated `--repo`, and one Git filter. Every repository uses its own config and Git worktree. A multi-repo report includes `repos` and may include `skippedRepos`. Fail-fast and cancellation prevent later repositories from starting. The ordinary single-repo report is unchanged.
- `mem search` and `mem sessions` support `--scope linked` and repeated `--repo`. Linked selection includes the base; a session that opened elsewhere can still match through structured evidence of work in a selected repository. This does not change the default all-scope search.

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

## `keel verify`

```sh
keel verify [-g | --gate <name...>] [--git] [--staged] [--base <ref>] [--fail-fast] [-j | --jobs <N|auto>] [--linked] [--repo <name|path>]... [--task <id>]
```

Runs configured gates with bounded parallelism. Choose `-j, --jobs <N|auto>` on the CLI, or `verify.jobs` in `.keel/config.yaml`. The CLI overrides configuration. The default `auto` uses at most the number of available CPUs and selected gates; `--jobs 1` runs serially.

Set a gate's `serial: true` to run it alone as a barrier in configuration order. Gates sharing a `group` never overlap within the same invocation. `--fail-fast` stops launching new gates after a failure and cancels their running peers' process groups. Cancelled gates have `cancelled: true` and `passed: false`.

Reports keep gates in configuration order and include `jobs`, `wallMs`, and each gate's `startedAtMs`. Path filtering (`--git` / `--staged` / `--base`), per-gate `timeoutMs` (default 120s, terminates the process group, exit code 124), and `maxOutputChars` (default 16,000, keeps the tail) still apply.

`env` injects a per-gate map of string values into the process environment; names cannot be empty or contain `=` or NUL. `os` may list `windows`, `macos`, `linux`, or `unix` (`macos` and `linux`). A gate that does not match the platform is listed in `skipped` and does not count as a failure.

## `keel hotspots`

```sh
keel hotspots [--commits <n>] [--limit <n>]
```

Ranks existing files by recent commit churn and bugfix/revert frequency (`score = fixTouches * 3 + touches`), aligned cleanly even in nested monorepos.

## `keel mem`

```sh
keel mem sources [--source <name>]
keel mem sessions [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--no-worktrees]
keel mem search <query> [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--exclude-session <ID>]... [--include-active] [--since <date|duration>] [--role <user|assistant|artifact>] [--per-session <N>] [--no-worktrees]
keel mem show <sessionId> [-n | --limit <count>]
```

Valid sources: `keel` (tasks and rules), `claude`, `codex`, `opencode`, `antigravity`, `gemini`, and `custom`. Unknown names are errors.

Linked `keel` and `custom` results include their owning repository's `root`. To read a hit or session, pass that value to `keel -C <root> mem show <sessionId>`. This also works for custom memory directories outside the repository and temporary `--repo` selections.

Search returns one best match per session. The default `--scope all` boosts every project match, including Keel and custom documents. Search skips search-command echoes and auto-excludes transcripts identified by `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, or `CODEX_THREAD_ID`. Repeat `--exclude-session <ID>` to match a full ID, an ID suffix, or part of a transcript filename stem; `--include-active` disables only the environment-based exclusion. `show` reads the original turns.

`mem search` and `mem sessions` include Git sibling worktrees for transcript attribution by default. This affects `project`, `linked`, and project boosting in `all`, without scanning sibling worktrees' Keel rule/task artifacts a second time. Use `--no-worktrees` (MCP `includeWorktrees: false`) to turn off the extension. Worktrees outside an MCP `--lock-root` are always excluded.

## `keel context`

```sh
keel context [--git | --staged | --base <ref>] [--linked] [--repo <name|path>]... [--no-body] [--sessions <N>] [--hotspots <N>]
```

Read-only startup summary: `openTasks`, `changedFiles`, `matchedRules`, `recentSessions`, and `hotspots`, plus `root` / `rootFallback` and any linked-repository skips or warnings. It defaults to working-tree changes and rule bodies; `--no-body` returns summaries. Recent sessions and hotspots each default to 5. Hotspots always describe the base repository. In linked mode `changedFiles` groups as `{root, files}`; `matchedRules` uses the same shape as `rules match`. A marked non-Git repository has empty Git-derived results. An unmarked directory returns a read fallback (`rootFallback: true`) with empty collections and no transcript scan.

## `keel migrate`

```sh
keel migrate scan
keel migrate plan
keel migrate cleanup [--dry-run] [--state-dir <dir>]
keel migrate rollback [--dry-run] [--force] [--state-dir <dir>]
```

Detects and safely retires conflicting legacy setups (Trellis across `.trellis/`, `AGENTS.md`, `CLAUDE.md`, `.agents/skills/trellis-*`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`; plus `.cursorrules`, Windsurf, Spec-Kit, BMAD) with SHA-256 external backup and conflict-safe rollback.

## `keel ablate` & `keel restore`

```sh
keel ablate [--dry-run] [--state-dir <dir>]
keel ablate status [--state-dir <dir>]
keel restore [--dry-run] [--force] [--state-dir <dir>]
```

Temporarily removes Keel surfaces into a SHA-256 verified external snapshot for A/B benchmarking and restores byte-for-byte. For `AGENTS.md` and `CLAUDE.md`, ablation removes only the Keel block and deletes the file if nothing remains.

## `keel mcp`

```sh
keel mcp [--root <path>] [--lock-root]
```

Starts the stdio JSON-RPC 2.0 MCP server exposing all 15 tools.

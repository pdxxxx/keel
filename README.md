<div align="center">

<img src="./assets/keel.png" width="84" height="84" alt="keel" />

# keel

**Repo rules, task specs, session memory, and verification gates for coding agents.**

<p>
  <a href="https://www.npmjs.com/package/@pdxxxx/keel"><img src="https://img.shields.io/npm/v/%40pdxxxx%2Fkeel?style=flat-square&color=cb3837" alt="npm version" /></a>
  <a href="https://github.com/pdxxxx/keel/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/pdxxxx/keel/ci.yml?style=flat-square&label=CI" alt="CI" /></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-MIT-2563eb?style=flat-square" alt="MIT License" /></a>
  <img src="https://img.shields.io/badge/rust-1.89%2B-dea584?style=flat-square&logo=rust&logoColor=black" alt="Rust 1.89+" />
</p>

<p>
  <a href="https://pdxxxx.github.io/keel/">Docs</a> ·
  <a href="./README_CN.md">简体中文</a> ·
  <a href="./ARCHITECTURE.md">Architecture</a> ·
  <a href="./CHANGELOG.md">Changelog</a>
</p>

</div>

---

Keel is a single Rust binary that stores project rules, optional task specs, and check commands under `.keel/`, searches local session logs across seven tools, and exposes 15 tools over stdio MCP.

It does not manage sub-agents, install editor hooks, or tie you to a specific coding tool.

## Install

```sh
# Recommended: installs the prebuilt native binary verified with SHA-256
npm install -g @pdxxxx/keel@latest
```

Or build directly from source with Rust 1.89+:

```sh
cargo install --git https://github.com/pdxxxx/keel --locked
```

Prebuilt binaries for Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`), and Windows (`x86_64`) are also attached to [GitHub Releases](https://github.com/pdxxxx/keel/releases).

### Upgrading

For an existing npm installation (Node.js 20+):

```sh
npm install -g @pdxxxx/keel@4.0.0 && keel --version
```

Expect `keel 4.0.0`. `keel update` refreshes managed repository templates, not the executable. Restart persistent MCP servers; `--lock-root` now defaults to project memory. See [other installers, repository upgrades and an agent prompt](https://pdxxxx.github.io/keel/guide/getting-started#upgrade).

## Quick Start

```sh
# 1. Initialize .keel/, AGENTS.md block, and standard .agents/skills/
keel init                         # use keel init --claude to create a Claude Code entry file

# 2. Record a path-scoped rule
keel rules add auth-rotation \
  --summary "Rotate refresh tokens atomically" \
  --body "Concurrent refreshes must not invalidate the new token." \
  --paths "src/auth/**"

# 3. Pull rules matching your current git diff
keel rules match --git

# 4. Search past sessions and .keel/ docs
keel mem search "refresh token" --scope project

# 5. Run checks matching your current git diff (drop --git for all gates)
keel verify --git --plan
keel verify --git
```

`--plan` previews only. After running, check `executed`, `coverage` and `gaps`: `passed: true` can mean zero checks ran. `--staged` filters by staged paths but runs against the working tree. [Cross-repository contracts](./docs/guide/architecture.md#contracts) can require checks in an unchanged SDK.

Before editing, use `keel context --paths src/auth/session.rs` for constraints. Prefer active rules with `keel mem search "refresh" --scope project --intent current` and open a hit with `keel mem show <id> --around <turn>`. Save evidence with `keel verify --task <id> --record` and resume with `keel context --task <id>`.

## Existing Repos & Migration

```sh
keel hotspots                    # rank existing files by recent bugfix churn
keel doctor                      # check config, managed markers, git, and stale rules
keel update --dry-run            # preview updates to managed blocks and skills
keel migrate scan                # inventory Trellis, .cursorrules, CLAUDE.md, etc.
keel migrate cleanup --dry-run   # preview safe removal (backed up; undo with `keel migrate rollback`)
```

## Commands

Global flags: `-C, --root <PATH>` and `--json`. Writes require a real `.keel/config.yaml` or `.git` marker (except `init`). JSON includes `root` and `rootFallback`; former arrays are under `items`.

| Command | Description |
| --- | --- |
| `keel init` | Creates `.keel/`, detects scripts, installs 5 skills, and updates `AGENTS.md` and any existing `CLAUDE.md`. Pass `--claude` to create `CLAUDE.md` if missing; `--reset-config` to replace existing config. |
| `keel update` | Refreshes managed blocks and templates; use `--dry-run` to preview. |
| `keel doctor` | Validates `.keel/config.yaml`, managed `AGENTS.md` and `CLAUDE.md` markers, `git`, and stale rules. |
| `keel rules` | `list`, `match [paths...] [--body] [--git \| --staged \| --base <ref>]`, `show <id>`, `add <id>`, `check [--stale \| --strict]`. |
| `keel task` | `create`, `list`, `show`, `link`, `unlink`, `done`, `reopen`, `archive`. Task IDs use today's date, replacing any date prefix in the slug; `done` suggests a gate or rule and can name relevant Git hotspots. |
| `keel verify` | Preview with `--plan`; save evidence with `--task <id> --record`. Runs gates in `.keel/config.yaml` (`--gate`, `--git`, `--staged`, `--base <ref>`, `--jobs N\|auto`, `--fail-fast`) with timeout and output-cap protection. |
| `keel context` | Read open tasks, changes, full matched rules, related sessions, and Git hotspots in one call. |
| `keel hotspots` | Ranks existing files by recent churn and bugfix commits (`--commits`, `--limit`). |
| `keel mem` | `sources`, `sessions`, `search`, `show` (`--scope project \| linked \| all`) across `.keel/`, Claude Code, Codex, OpenCode, Antigravity, Gemini, and custom dirs. |
| `keel migrate` | `scan`, `plan`, `cleanup [--dry-run]`, `rollback` backed by SHA-256 external snapshots. |
| `keel ablate` / `restore` | Temporarily removes Keel surfaces, including the managed blocks in both guidance files, and restores byte-for-byte. |
| `keel mcp` | Starts the stdio MCP server (15 tools, multi-repo per-call `root`, optional `--lock-root`). |

`keel mem search` ranks CJK and Latin tokens, identifiers, and quoted phrases. By default it returns one match per session; adjust with `--per-session`, `--since`, and `--role`. `--scope all` retains the project boost. Use `--source keel` for `.keel/` tasks and rules; unknown sources are errors. Search skips command echoes and excludes active transcripts identified by `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, or `CODEX_THREAD_ID`. Pass `--include-active` to ignore those environment variables, or repeat `--exclude-session <ID>` to exclude specific sessions. Use `keel mem show <ID>` to read the transcript.

Start a new session with `keel context`. Gates can declare `env` and `os`; ignore `.keel/config.local.yaml` in Git and use it for machine-specific repo paths, jobs, and memory sources. Project memory includes sessions from sibling Git worktrees by default without rescanning their rules or tasks. Use `--no-worktrees` for this checkout only.

## Across repositories

Use `keel -C <target-repo>` even when your terminal opened elsewhere; in MCP pass `root`. To link any number of repositories, add optional `repos: [{ name: sdk, path: ../sdk }]` to the primary repo's `.keel/config.yaml`, repeat `--repo <name|path>` for a zero-config selection, or opt in to linked operations with workspace folders in MCP. Links expand one hop and missing checkouts are reported as skips. An explicitly selected missing repository is an error.

```sh
keel -C app task create "Update shared API" --repo ../sdk --repo ../worker
keel -C app task list --linked --repo ../worker
keel -C app verify --task <id> --git
keel -C app mem search "schema rollout" --scope linked
```

Unpinned `keel rules match` groups absolute paths by repository, even from a non-repository parent. `keel rules match --git --linked` uses each selected repository's own Git changes. No cross-repository Git writes or agent orchestration are performed.

Linked `keel` and `custom` memory results include the owning repository's `root`. Use `keel -C <root> mem show <sessionId>` to read the result, or pass its `root` to MCP `keel_mem_show`.

## MCP Server

A single `keel mcp` process can serve multiple repositories safely (including behind MCP hubs/aggregators). Every tool accepts an optional `root` argument as highest priority.

**Codex CLI (global)**

```sh
codex mcp add keel -- keel mcp
```

**Standard `mcpServers` JSON** (Claude Code, Cursor, OpenCode, Antigravity)

```json
{
  "mcpServers": {
    "keel": {
      "command": "keel",
      "args": ["mcp"]
    }
  }
}
```

Use `--root <path> --lock-root` to fence repository access and default memory to `project`. `--memory-scope project|linked|all` limits search, session lists, opening by ID and context.

`keel_mem_search` accepts `excludeSession` and `includeActive`. `keel_task_update` with `action: "done"` returns `distillHint` without writing it to `meta.json`.

<details>
<summary>Exposed MCP tools (15)</summary>

- `keel_rules_list` · `keel_rules_match` · `keel_rules_show` · `keel_rules_add` · `keel_rules_check`
- `keel_task_list` · `keel_task_create` · `keel_task_show` · `keel_task_update`
- `keel_verify` · `keel_hotspots` · `keel_context`
- `keel_mem_search` · `keel_mem_sessions` · `keel_mem_show`

</details>

## Repository Layout

```text
.keel/
  config.yaml        # verify gates (paths, timeoutMs, maxOutputChars) & memory sources
  rules/             # path-scoped markdown rules (YAML frontmatter)
  tasks/             # optional task specs (meta.json + spec.md)
AGENTS.md            # managed block (<!-- KEEL:START --> ... <!-- KEEL:END -->)
CLAUDE.md            # optional Claude Code entry with the same managed block
.agents/skills/      # keel-plan, keel-verify, keel-distill, keel-mem, keel-migrate
```

## License

[MIT](./LICENSE)

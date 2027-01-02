<div align="center">

<img src="./assets/keel.png" width="84" height="84" alt="keel" />

# keel

**Path-scoped rules, session memory, output compaction, semantic code search, and targeted checks for Claude Code, Codex, Antigravity, OpenCode, Cursor and Gemini CLI.**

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

<div align="center">
  <img src="./assets/demo.gif" width="840" alt="keel demo: edit a file, match path-scoped rules with keel rules match --git, and run targeted gates with keel verify --git" />
</div>

### Why not put everything in `CLAUDE.md` or `AGENTS.md`?

- **Load only rules for changed files**: long instruction files get skimmed or ignored; `keel rules match --git` returns only the rules matching your current git diff.
- **Run matching checks and report coverage**: `keel verify --git` runs only the checks tied to edited paths and prints `executed`, `coverage`, and `gaps`.
- **Search past sessions locally**: when you start a new session or switch tools, `keel mem search` searches local logs across Claude Code, Codex, Antigravity, OpenCode, Gemini, `.keel/`, and custom dirs.
- **Read shorter logs and search the code.** `keel run --compact` summarizes noisy output. Use `keel output show` to inspect saved originals and `keel code search` for opt-in semantic retrieval with local edits.

Keel is a single Rust binary that stores project rules, optional task specs, and check commands under `.keel/`, searches local session logs across seven sources, compresses shell output locally, exposes 17 tools over stdio MCP, and ships a one-click `.mcpb` extension for Claude Desktop. [Opt-in remote context](docs/remote-context.md) adds semantic code and memory search while reading matched excerpts directly from local files.

Your coding tool controls sub-agents. Keel installs no hooks by default. Optional reminders run the same binary, read context and never block a turn.

## Install

```sh
# Recommended: installs the prebuilt native binary verified with SHA-256
npm install -g @pdxxxx/keel@latest
```

Or build directly from source with Rust 1.89+:

```sh
cargo install --git https://github.com/pdxxxx/keel --locked
```

[GitHub Releases](https://github.com/pdxxxx/keel/releases) provides binaries for Linux (`x86_64`, `aarch64`), macOS (Apple Silicon and Intel), and Windows x64.

### Claude Desktop

Choose the [release](https://github.com/pdxxxx/keel/releases) `.mcpb` matching your OS and CPU, open it in Claude Desktop, and select a trusted Git or Keel project. Or use the installed CLI: `keel -C <repo> desktop install --global --dry-run`, then omit `--dry-run` to apply. Avoid installing a second copy if another MCP hub or manager already registers Keel. [Setup, permissions and verification](docs/claude-desktop.md).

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

# 5. Run checks matching your current git diff (drop --git to run all)
keel verify --git --plan
keel verify --git
```

`--plan` previews only. After running, check `executed`, `coverage` and `gaps`: `passed: true` can mean zero checks ran. `--staged` filters by staged paths but runs against the working tree. [Cross-repository contracts](https://pdxxxx.github.io/keel/guide/architecture#contracts) can require checks in an unchanged SDK.

Before editing, use `keel context --paths src/auth/session.rs` for constraints. Prefer active rules with `keel mem search "refresh" --scope project --intent current` and open a hit with `keel mem show <id> --around <turn>`. Save evidence with `keel verify --task <id> --record` and resume with `keel context --task <id>`.

## Existing Repos & Migration

```sh
keel hotspots                    # rank existing files by recent bugfix churn
keel doctor                      # check config, managed markers, git, and stale rules
keel doctor --global             # inspect host integrations; --probe checks MCP tool discovery
keel update --dry-run            # preview updates to managed blocks and skills
keel migrate scan                # inventory Trellis, .cursorrules, CLAUDE.md, etc.
keel migrate cleanup --dry-run   # preview safe removal (backed up; undo with `keel migrate rollback`)
```

## Upgrading

For an existing npm installation (Node.js 20+):

```sh
npm install -g @pdxxxx/keel@5.3.0 && keel --version
```

For this version, confirm the output is `keel 5.3.0`. Restart persistent MCP servers and run `keel update --dry-run` to preview updated managed guidance and skills. Hook registration is optional and requires a separate command. See [other installers, repository upgrades and an agent prompt](https://pdxxxx.github.io/keel/guide/getting-started#upgrade).

## Commands

Global flags include `-C, --root <PATH>` and `--json`. Repository writes require a real `.keel/config.yaml` or `.git` marker except during `init`. `keel hook` defaults to project settings. `keel compact init` defaults to home settings. Repository reports include `root` and `rootFallback`, with lists under `items`. `hook emit` uses native host JSON, `run` and `compact --format` use streams, and `output list --json` returns a path-free array.

| Command | Description |
| --- | --- |
| `keel init` | Creates `.keel/`, detects scripts, installs 6 skills including `keel-align`, and updates `AGENTS.md` and any existing `CLAUDE.md`. Pass `--claude` to create `CLAUDE.md` if missing; `--reset-config` to replace existing config. |
| `keel update` | Refreshes managed blocks and templates; use `--dry-run` to preview. |
| `keel doctor` | Validates `.keel/config.yaml`, managed `AGENTS.md` and `CLAUDE.md` markers, repository hook settings, `git`, and stale rules. |
| `keel desktop` | Inspect, install, or remove a project-locked Claude Desktop MCP entry. Desktop Code shares Claude Code hooks. |
| `keel hook` | Manage five hosts' reminders and six hosts' optional shell rewrites. OpenCode uses a plugin for Compact only. |
| `keel compact init` / `keel rewrite` | [Set up shell integration](docs/compact-hooks.md) or preview a proposed command offline without executing it. |
| `keel run` / `compact` | [Run literal arguments once or reduce stdin](docs/compact-engine.md). For configured gates use [`keel verify --compact`](docs/compact-verify.md). |
| `keel output` / `gain` | [List and recover local outputs, or summarize measured characters](docs/compact-storage.md). Automatic aggregate reporting is on for trusted user-configured destinations. |
| `keel rules` | `list`, `match [paths...] [--body] [--git \| --staged \| --base <ref>]`, `show <id>`, `add <id>`, `check [--stale \| --strict]`. |
| `keel task` | `create`, `list`, `show`, `link`, `unlink`, `done`, `reopen`, `archive`. Task IDs use today's date, replacing any date prefix in the slug; `done` suggests a gate or rule and can name relevant Git hotspots. |
| `keel verify` | Preview with `--plan`; save evidence with `--task <id> --record`. Runs gates in `.keel/config.yaml` (`--gate`, `--git`, `--staged`, `--base <ref>`, `--jobs N\|auto`, `--fail-fast`) with timeout and output-cap protection. |
| `keel context` | Read open tasks, changes, full matched rules, related sessions, and Git hotspots in one call. |
| `keel hotspots` | Ranks existing files by recent churn and bugfix commits (`--commits`, `--limit`). |
| `keel mem` | `sources`, `sessions`, `search`, `show` (`--scope project \| linked \| all`) across `.keel/`, Claude Code, Codex, OpenCode, Antigravity, Gemini, and custom dirs. |
| `keel migrate` | `scan`, `plan`, `cleanup [--dry-run]`, `rollback` backed by SHA-256 external snapshots. |
| `keel ablate` / `restore` | Temporarily removes Keel files, guidance blocks and repository hook entries, then restores the original bytes. |
| `keel mcp` | Starts the stdio MCP server (17 tools, multi-repo per-call `root`, optional `--lock-root`). |

`keel mem search` ranks CJK and Latin tokens, identifiers, and quoted phrases. By default it returns one match per session; adjust with `--per-session`, `--since`, and `--role`. `--scope all` retains the project boost. Use `--source keel` for `.keel/` tasks and rules; unknown sources are errors. Search skips command echoes and excludes active transcripts identified by `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, or `CODEX_THREAD_ID`. Pass `--include-active` to ignore those environment variables, or repeat `--exclude-session <ID>` to exclude specific sessions. Use `keel mem show <ID>` to read the transcript.

Start a new session with `keel context`. Gates can declare `env` and `os`; ignore `.keel/config.local.yaml` in Git and use it for machine-specific repo paths, jobs, and memory sources. Project memory includes sessions from sibling Git worktrees by default without rescanning their rules or tasks. Use `--no-worktrees` for this checkout only.

## Compact in Keel 5.3.0

With Compact enabled, `rg -n handler src | Select-Object -First 12` selects 12 original lines in PowerShell before Keel groups the matches. The same [display pipeline support](docs/compact-hooks.md#display-pipelines) covers `Get-Content`, process tables and Git diffs. Saved transcripts contain the selected text. Process tables record counts only.

```sh
keel rewrite 'cd app && npm test'
keel run --compact -- cargo test --locked
keel compact init --dry-run
keel compact init --host claude,codex --status
keel output list
```

`keel rewrite` previews a shell change offline. `run --compact` runs a command once for a human-readable view. The built-in policy summarizes whole streams, including Git, search, build, test and CI output. For exact data use `keel run --full -- cargo test --locked`. On Windows, Keel runs recognized npm, pnpm, yarn and npx shims via Node and falls back to `cmd.exe` for other `.cmd` and `.bat` files.

**Automatic rewriting is opt-in.** `keel compact init` detects global installations of Claude Code (Bash and PowerShell), Codex, Antigravity, OpenCode (V1 and V2 plugin), Cursor and Gemini CLI. Review the preview before omitting `--dry-run`. Select a subset with `--host claude,codex`. For a repository use `--local --host codex`. Check host permissions and [RTK migration](docs/compact-hooks.md#rtk-coexistence-and-rollback) before switching.

[Compact](docs/compact-engine.md) selects the filter automatically. Use `keel output show <id> --full` to recover a saved original in the same repository. Unique ID prefixes of at least eight lowercase hex characters work.

[Local SQLite storage](docs/compact-storage.md) compresses eligible transcripts, which can include secrets. Use `keel run --full -- …` to skip capture. Cleanup limits the cache to 24 hours, 1,024 entries and 256 MiB of original text. Registered projects report aggregate counters to trusted services.

## Search while editing

Use `keel code search "where is login retried?"` even during `indexing`. Remote candidates are checked against current files and merged with local edits. `availability` and `semanticCoverage` are independent. `--lexical --no-sync` queries without uploading or calling a model. Auto (default) and `--deep` (MCP `deep: true`) can plan and rerank with a compatible server.

Remote search deadlines are 8 seconds for Lexical, 50 for Auto and 120 for Deep, subject to shorter explicit timeouts. Inspect `stageOutcomes` and `planCacheHit` in JSON for stage-level failures and plan reuse. Network failure or a missing snapshot can yield partial local matches, not a proof of absence. Authorization errors remain errors. Use `keel index watch` for continuous background uploads.

## Intent and optional reminders

For ambiguous requests, `keel-align` checks the code and prior decisions, then asks only about unresolved choices with recommended defaults. It creates no files. Once confirmed, `keel-plan` records work spanning steps, repositories or sessions. Clear small edits can go straight to implementation.

Under `## Open Questions` in `spec.md`, write `- [ ] Which format should we ship?`. Mark a decision `- [x]` or move it to Decisions & Notes. `keel task show <id>` and `keel context --task <id>` expose `openQuestions`. Remaining questions prompt a reminder on completion.

```sh
keel hook install --target codex --dry-run
keel hook install --target codex
keel hook status
keel hook uninstall --target codex
```

Each registration calls `keel hook emit` directly. Claude, Codex and Gemini get prompt reminders. Antigravity and Cursor get one at session start. In `.keel/config.yaml` or `.keel/config.local.yaml`, `hooks.reminder` and `hooks.repoSignals` default to true. `hooks.gitTimeoutMs` defaults to 200. Use 0 to skip Git. [See host paths, scope and examples](https://pdxxxx.github.io/keel/guide/commands#keel-hook).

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

**Standard `mcpServers` JSON** (Claude Code, Antigravity, OpenCode, Cursor)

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

`keel_mem_search` accepts `excludeSession` and `includeActive`. `keel_task_update` with `action: "done"` returns `distillHint` and, when needed, `openQuestionsHint`. Neither hint goes into `meta.json`.

<details>
<summary>Exposed MCP tools (17)</summary>

- `keel_rules_list` · `keel_rules_match` · `keel_rules_show` · `keel_rules_add` · `keel_rules_check`
- `keel_task_list` · `keel_task_create` · `keel_task_show` · `keel_task_update`
- `keel_verify` · `keel_hotspots` · `keel_context`
- `keel_mem_search` · `keel_mem_sessions` · `keel_mem_show`
- `keel_code_search` · `keel_code_status`

</details>

## Repository Layout

```text
.keel/
  config.yaml        # verify gates (paths, timeoutMs, maxOutputChars) & memory sources
  rules/             # path-scoped markdown rules (YAML frontmatter)
  tasks/             # optional task specs (meta.json + spec.md)
AGENTS.md            # managed block (<!-- KEEL:START --> ... <!-- KEEL:END -->)
CLAUDE.md            # optional Claude Code entry with the same managed block
.agents/skills/      # keel-align, keel-plan, keel-verify, keel-distill, keel-mem, keel-migrate
```

## License

[MIT](./LICENSE)

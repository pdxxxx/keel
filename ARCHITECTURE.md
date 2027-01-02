# Architecture

Keel is a single pure-Rust executable (`keel`) that serves both the CLI and the stdio MCP server from one codebase.

## Design choices

Keel assumes your coding tool (Claude Code, Codex, Cursor, OpenCode, Antigravity, Gemini CLI) already handles planning, code search, and sub-agent scheduling well. Keel stays strictly in the repository contract, local memory, and verification layer:

- No custom sub-agent definitions or dispatch rules.
- `keel init` and `keel update` never register hooks. Explicit reminders only read context and always fail open. The sole interception exception is opt-in shell rewriting. Never answer `PermissionRequest`, grant blanket approval or change host trust.
- No Python or Node.js runtime required to run `keel` (the npm package `@pdxxxx/keel` is a zero-dependency launcher that downloads the SHA-256 verified Rust binary from GitHub Releases).
- No built-in LLM API calls.
- Optional remote semantic context uses a synchronous HTTP client; see [remote context](docs/remote-context.md). The service returns pointers, and Keel hydrates local code and memory without introducing an LLM runtime.
- No task directory required for small edits.

## Code layout

- `Cargo.toml`, `src/` — single Rust crate producing `keel`:
  - `main.rs` / `cli.rs` — CLI parser (`-C/--root`, `--json`, clean single-line `stderr` diagnostics)
  - `mcp.rs` & `mcp_root.rs` — stdio JSON-RPC 2.0 MCP server (`2024-11-05`, 17 tools, per-call `root`, `initialize` `rootUri`/`workspaceFolders`, homeless-cwd write guard, `--lock-root`)
  - `init.rs` & `doctor.rs` — non-destructive `init`, template-only `update`, strict config & marker `doctor`
  - `hook.rs` — host configuration, advisory context and native output formats. `git.rs` bounds the read-only status process group.
  - `hook/compact.rs` and `hook/compact/` — JSON adapters, the managed OpenCode plugin and the batch installer
  - `compact/` — lexical rewrite, Windows launch, built-in filters and the verification reducer
  - `compact_store/` — local transcript retention, recovery and aggregate counters
  - `repos.rs` & `linked.rs` — canonical, bounded one-hop repository selection shared by CLI and MCP
  - `context.rs` — read-only aggregation of tasks, changes, body-aware rules, project memory, and current-root hotspots
  - `plan.rs` — gate selection, required obligations and one-hop contract triggers shared by preview and execution
  - `evidence.rs` — open questions, acceptance checklist, handoff notes and opt-in task verification records
  - `rules.rs`, `tasks.rs`, `verify.rs`, `mem.rs`, `migrate.rs`, `ablate.rs`, `snapshot.rs`, `config.rs`, `git.rs`, `paths.rs`
- `tests/` — real child-process CLI (`tests/cli.rs`) and stdio MCP (`tests/stdio.rs`) integration suites.
- `npm/` — zero-dependency npm wrapper (`npm/install.js`, `npm/bin/keel.js`, `npm/test.mjs`).
- `docs/` — standalone VitePress documentation site deployed to GitHub Pages.

## On-disk formats

### Rules (`.keel/rules/**/*.md`)

```markdown
---
id: auth-token-rotation
summary: Rotate refresh tokens atomically
severity: invariant
paths:
  - src/auth/**
---

Explain why this invariant exists.
```

- `severity`: `invariant`, `guideline`, or `adr` (defaults to `guideline`).
- `rules show` returns the exact rule with its trimmed Markdown body; ordinary matching omits `body` unless requested.
- `paths`: POSIX globs (`*`, `**`, `**/`, `?`). Empty or omitted means global.
- Matching rejects malformed scope fields. `status: superseded` requires `supersededBy` pointing to an active rule and removes the old rule from matching. `verifiedBy` references local gate names. `reviewedAt` is an optional ISO date. The managed `index` name is reserved.
- Frontmatter starts with `---` on line 1 and closes only on a standalone `---` line (LF, CRLF, or EOF).
- `keel rules check --stale` warns on dead path globs, rules over 80 lines, and more than 5 global rules (`--strict` fails on warnings).

### Tasks (`.keel/tasks/<YYYY-MM-DD>-<slug>/`)

- `meta.json`: `id`, `title`, `status` (`open` | `done`), `createdAt`, `updatedAt`, optional `repos` selectors (configured aliases or portable paths, never private session IDs).
- `spec.md` holds Goal, Non-Goals, Open Questions, Acceptance Criteria, Decisions & Notes and Handoff. `keel-align` clarifies the goal read-only. `keel-plan` records the agreement for work spanning steps, repositories or sessions.
- `keel-verification.json`: optional last run from `verify --task <id> --record`. It records named gate outcomes and manual checklist state separately from task status, without commands or logs. See [task evidence](./docs/guide/commands.md#keel-task).
- `research/`: optional persisted notes.
- Archived tasks live under `.keel/tasks/archive/<id>/`. Task IDs with `..` or absolute paths are rejected.
- Slugs keep Unicode letters and digits and replace a leading date with today’s date. Up to 48 characters are retained. Active and archived IDs are reserved. Reopening an archived task moves it back to the active list without replacing a conflicting task.
- Only a `done` response includes `distillHint`. It recommends an executable verification gate or a path-scoped rule and may list up to three of the top Git hotspots, preferring matches in uncommitted changes and falling back to the latest commit. Git inspection is best effort; the hint is not part of `meta.json`.

`task show` and `context --task` expose checkboxes under `## Open Questions` or `## 待决问题` as `openQuestions` entries with `text` and `resolved`. Fenced examples and plain bullets are ignored. An empty list is omitted. Unresolved decisions add an ephemeral `openQuestionsHint` to `done` without blocking completion or changing verification.

### Optional host reminders

The managed block and six skills work without hooks. An explicit reminder install registers only `keel hook emit --host <host>`. Claude and Codex use `UserPromptSubmit`, Gemini uses `BeforeAgent`, Cursor uses `sessionStart` and Antigravity uses `SessionStart`. For `keel hook`, only `--global` selects home settings. See the [host settings and commands](./docs/guide/commands.md#keel-hook).

The following defaults apply in `.keel/config.yaml`. The local file overrides individual fields. These switches never install hooks.

```yaml
hooks:
  reminder: true
  repoSignals: true
  gitTimeoutMs: 200
```

The emitter uses a nonempty `cwd` or the first nonempty `workspace_roots` entry from stdin before falling back to the working directory. Outside a Keel project it skips all task and Git work. Inside one, it lists the two newest open tasks with unresolved questions by descending ID, counts any additional tasks and shows up to five active invariant IDs matching changed files. A zero timeout disables Git. A timeout terminates the process group and drops only that signal. The host receives `{}` when there is no context. Reminder responses never contain an allow or deny decision.

### Compact in Keel 5.3.1

[`keel compact init`](./docs/compact-hooks.md) detects hosts in the user scope by default. `--local` selects all six repository targets unless `--host` limits the list. `keel hook install --host <host> --compact` defaults to the project. Neither command enables reminders implicitly. Explicit `--replace-rtk` on `compact init` backs up competing JSON registrations before writing. Foreign plugins remain untouched.

```mermaid
flowchart LR
    A[Five JSON hook adapters] -->|Command and applicable deny patterns| B[Offline lexical rewrite]
    C[OpenCode V1 and V2 plugin] -->|keel rewrite --stdin| B
    B -->|Proposal or no change| D[Host]
    D -->|Runs wrapped command| E[keel run --compact]
    D -->|Runs a display pipeline| I[keel compact reads the final text]
    I --> G
    I --> H
    E --> F[Independent stream filters]
    F --> G[Display and child status]
    F --> H[Optional local transcript and counters]
```

`keel rewrite` and the adapters share `crate::compact::rewrite_command`. It uses blacklist exclusions, preserves eligible chains and rejects a proposal if a recognized destructive form or supplied deny pattern matches. The lexical engine never executes the input. JSON adapters check applicable `permissions.deny` entries. The CLI receives no host policy. The host controls execution.

- Claude Code (Bash and PowerShell) and Codex pair `PreToolUse` `permissionDecision: "allow"` only with the exact `updatedInput` rewrite.
- Antigravity changes only `overwrite.CommandLine`. Cursor registers `beforeShellExecution` and also accepts shell `preToolUse`. Gemini CLI uses `BeforeTool`. Cursor and Gemini pair their decisions with changed shell input.
- OpenCode loads one managed TypeScript module for V1 `tool.execute.before` and V2 `execute.before` and calls `keel rewrite --stdin`.

The [runner](./docs/compact-engine.md) starts the child once. Windows runs recognized npm, pnpm, yarn and npx shims via Node, falls back to `cmd.exe /d /s /c` for other `.cmd` and `.bat` files and manages filtered children in a Job Object. One policy handles each eligible stream up to 8 MiB as a whole and processes larger streams in bounded blocks.

For [display pipelines](./docs/compact-hooks.md#display-pipelines), the original shell selects lines and renders objects before the stdin filter. The PowerShell stage scopes UTF-8 encoding locally and restores the native exit code. Process tables record aggregate counters only.

[Storage](./docs/compact-storage.md) uses a per-user SQLite database. A transaction commits the checksummed ledger and zlib payloads together. Expiry and LRU eviction limit retained originals to 24 hours, 1,024 entries and 256 MiB before compression. The CLI resolves short IDs within the project and credits a recovery after flushing the output.

### Verification gates (`.keel/config.yaml`)

```yaml
version: 1
verify:
  jobs: auto
  gates:
    - name: api-test
      command: pnpm --filter api test
      paths:
        - packages/api/**
      timeoutMs: 120000
      maxOutputChars: 16000
memory:
  sources: []
repos:
  - name: sdk
    path: ../sdk
```

- `jobs` bounds scheduling. `serial: true` is exclusive; a named `group` prevents overlapping gates from that group within a run. Fail-fast and cancellation stop only process trees owned by the run; output order follows configuration.
- `timeoutMs` defaults to `120000` (`0` disables timeout). Timed-out gates terminate their process tree and report `exitCode: 124` with `timedOut: true`.
- `maxOutputChars` defaults to `16000` (`0` disables truncation). Oversized logs keep the tail (preserving error summaries) with a truncation header.
- `env` injects a string-to-string map into the child process. `os` restricts a gate to Windows, macOS, Linux, and/or Unix (Linux and macOS); an excluded gate is skipped, not failed.
- `.keel/config.local.yaml` may override repo paths by name, override jobs and individual hook settings, and append deduplicated memory directories. It is not a root marker, should be Git-ignored, and is never archived by ablation.
- Invalid or unknown keys in `.keel/config.yaml` are caught by `keel doctor` and fail closed before gates run.
- `--plan` returns readiness rather than pass/fail and never launches a gate. An execution reports gate success and required obligations separately from path coverage. `--staged` selects paths and always runs on the working tree. Missing required checks fail. [One-hop contracts](./docs/guide/architecture.md#contracts) force consumer checks on producer changes and supply the actual producer checkout as `KEEL_CONTRACT_ROOT`.

### Memory (`src/mem.rs`)

Search hits carry a one-based turn number. Use `mem show <id> --around <turn>` to read a window. The default history search preserves relevance; current intent prioritizes active rules. MCP memory ceilings apply to search, session summaries, context and detail: `--memory-scope project|linked|all` defaults to project with a locked root and all otherwise. A restricted server excludes environment and external custom sources. Project attribution is per transcript, not per turn.

Streaming, read-only scan across seven sources:

- `keel`: `.keel/tasks/` and `.keel/rules/` Markdown files
- `claude`: `~/.claude/projects/**/*.jsonl`
- `codex`: `~/.codex/sessions/**/*.jsonl`
- `opencode`: `~/.local/share/opencode/**/*.jsonl`
- `antigravity`: `~/.gemini/antigravity/brain/*/.system_generated/logs/transcript.jsonl`
- `gemini`: `~/.gemini/tmp/*/chats/*.json`
- `custom`: directories in `.keel/config.yaml` (`memory.sources`) and `KEEL_MEM_DIRS`

`--scope project` restricts results to the current repository. `--scope linked` combines direct links and temporary selections, reads each selected repository's Keel artifacts, and includes a transcript if its metadata or structured tool inputs identify any selected repository. A transcript can belong to several repositories; ordinary prose, tool outputs, and memory-search echoes do not affect ownership. Sibling Git worktree roots extend transcript ownership and boosting by default, including linked scopes, without adding sibling artifacts. The opt-out is `--no-worktrees` / `includeWorktrees: false`. Search in `--scope all` adds the same 5-point boost to project hits, including Keel and custom documents. Search tokenizes mixed-language text and ranks with BM25-style statistics, phrase/proximity and recency bonuses. Search selects the highest-scoring turn per session by default; `--per-session` permits more results. Unknown `source` values are errors.

Search ignores obvious search invocations and echoes of its current query in transcripts. CLI `--exclude-session <ID>` (repeatable) and MCP `excludeSession` match a full ID, an ID suffix, or part of a transcript filename stem. Unless `--include-active` / `includeActive` is set, search also excludes transcripts matched by nonempty `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, or `CODEX_THREAD_ID`. These filters are search-only; `mem show` still reads the original turns.

Linked Keel/custom hits and session summaries include `root`, the repository whose configuration selected that document. Pass this root to `mem show` with `-C` or MCP `root`; this also locates custom directories outside the repository. The outer response root continues to identify the repository where the query started.

### Managed guidance

`init` upserts the Keel block in `AGENTS.md` and an existing `CLAUDE.md`; `init --claude` also creates a missing `CLAUDE.md`. `update` refreshes the Claude file only if it already has the block, including in previews. Edits preserve the surrounding prose and newline style. `doctor` checks both files for malformed, unpaired, or overlapping markers when a Keel block is present, and requires the block in `AGENTS.md`.

### External SHA-256 snapshots (`src/snapshot.rs`)

`keel ablate` (`~/.keel-ablate/<repo-hash>/`) and `keel migrate cleanup` (`~/.keel-migrate/<repo-hash>/`) share one transaction-safe snapshot engine:

1. Rejects symlinks anywhere along workspace or backup paths.
2. Writes and SHA-256 verifies every backup file before mutating the repository.
3. Ablation strips Keel blocks in `AGENTS.md` and `CLAUDE.md` and removes Keel registrations from repository settings, dropping files that become empty. Migration cleanup preserves Keel entries and removes Trellis blocks and hooks. Both operations leave global settings alone.
4. Verifies every path against post-operation hashes before restoring (refusing conflicts unless `--force` is passed).

### Multi-repo MCP root resolution (`src/mcp_root.rs`)

The input reader handles cancellation independently. One verification worker uses an immutable snapshot of the session roots and revalidates repository markers. The event loop serves reads and pings during verification, serializes writes and further runs, and writes whole JSON-RPC responses. Clients correlate responses by ID.

Remote code search/status and semantic memory search use a separate pool of at most four synchronous workers, with queued requests retaining their session-root snapshot. Local reads, pings and cancellation remain on their existing paths; verification still has its own single worker and mutating-tool queue. Cancelled remote replies are discarded, and EOF cancels queued/in-flight remote work before joining. HTTP cancellation is cooperative: an in-flight request is bounded by the configured timeout rather than forcibly interrupted.

Shared hubs can start in an unmarked directory: valid per-call roots attach opt-in background watchers through a bounded eight-root LRU pool. Evicted watchers are stopped and reaped without joining on the event loop; shutdown stops all watchers before joining. Up to eight retiring threads and eight pending root touches bound churn. Canonical-root sync locks serialize only the same repository, allowing unrelated repositories to sync concurrently. Root markers, HOME exclusion, lock boundaries and memory policy still apply.

1. Per-call `arguments.root` takes precedence over startup `--root`.
2. Without either, `keel_rules_match` infers the repository from absolute `paths`. Multiple repositories produce ordered `projects` groups. Relative paths are interpreted against the selected repository; a pinned root rejects absolute paths outside it.
3. Otherwise, the server uses distinct valid repositories from `initialize.rootUri` and all `initialize.workspaceFolders`, in that order. When the client advertises `roots`, the server requests `roots/list` after initialization and when notified that roots changed; a successful list replaces the initial candidates. With several candidates, reads choose the first and ordinary writes require an explicit `root`. An opted-in multi-repository verify can use the first advertised workspace as its anchor and include the rest.
4. Without session candidates, discovery tries the process working directory. An existing `.keel/config.yaml` is a strong marker; an orphan `.keel/` is not a marker and may be reported by `keel doctor`. Otherwise discovery can use the nearest `.git` file or directory. Implicit discovery stops before HOME, the filesystem root, or a directory in `KEEL_CEILING_DIRS` (native path-list syntax).

Linked operation targets are deduplicated by canonical path. Configured links expand exactly one hop, and missing configured or task-linked repositories are reported without failing partial checkouts. Explicitly selected missing repositories are errors; lock boundaries also apply to config, task selectors and inferred paths. Verification runs the repositories in order, each using its own config and Git changes. Keel neither copies task specs to other repositories nor coordinates their Git changes.

Writes and verification refuse to run without a repository marker; initialize a repository first or select the right root. `--root <dir> --lock-root` also rejects any resolved repository outside the canonical lock. MCP results and CLI JSON identify the actual `root` and whether a read used the unmarked-directory `rootFallback`; arrays are carried in `items` so this metadata is preserved.

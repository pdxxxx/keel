# Architecture & Formats

Keel is a single pure-Rust executable (`keel`) serving both the CLI and the 17-tool stdio MCP server from one codebase.

## Design boundaries

Keel assumes your coding tool (Claude Code, Codex, Antigravity, OpenCode, Cursor, Gemini CLI) already handles planning, code search, and sub-agent execution well. Keel deliberately avoids:

- Custom sub-agent definitions or dispatch rules.
- Automatic hook installation and handling permission requests. [Reminders](./commands.md#keel-hook) are read-only and fail open. [Shell rewriting](../compact-hooks.md) requires a separate opt-in. Claude Code and Codex pair `allow` only with the exact `updatedInput` rewrite. Antigravity changes `CommandLine`. Cursor and Gemini CLI return changed shell input. OpenCode uses a managed V1 and V2 plugin.
- Python or Node.js runtimes for core execution (`@pdxxxx/keel` on npm is a zero-dependency launcher that downloads and SHA-256 verifies the prebuilt Rust binary).
- Built-in LLM API calls.
- Requiring a task directory for small changes.

## Repository layout

- `Cargo.toml`, `src/` — pure-Rust CLI, MCP server (`src/mcp.rs`, `src/mcp_root.rs`), and shared domain modules.
- `tests/` — real child-process integration suites (`tests/cli.rs`, `tests/stdio.rs`).
- `npm/` — zero-dependency npm installer (`npm/install.js`), launcher (`npm/bin/keel.js`), and `node:test` suite (`npm/test.mjs`).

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
- `paths`: POSIX globs (`*`, `**`, `**/`, `?`). Empty or omitted means global.
- Frontmatter starts with `---` on line 1 and closes only on a standalone `---` line.

### Tasks (`.keel/tasks/<YYYY-MM-DD>-<slug>/`)

- `meta.json`: `id`, `title`, `status` (`open` | `done`), `createdAt`, `updatedAt`.
- `spec.md` covers Goal, Non-Goals, Open Questions, Acceptance Criteria, Decisions & Notes and Handoff.
- `research/`: optional notes directory.
- Archived tasks live at `.keel/tasks/archive/<id>/`. Task IDs with `..` or absolute paths are rejected.
- Only `done` returns `distillHint` and, for unresolved questions, `openQuestionsHint`. Both stay out of `meta.json`.

### Linked repositories (`.keel/config.yaml`)

```yaml
version: 1
repos:
  - name: sdk
    path: ../shared-sdk
  - name: infra
    path: /work/platform/infrastructure
```

`repos` is optional; omit it for ordinary single-repository use. Each name must be nonempty and unique in this config, and each path must be nonempty. Paths can be absolute or relative to the repository root. Relative paths are usually easier to share. Keel resolves real repository roots and de-duplicates canonical paths. Expansion follows only direct links, so mutual links never recurse; CI with a partial checkout can skip missing associated repositories and report them. `keel doctor` warns about missing linked repositories without deleting them; an explicitly requested unavailable repository is an error. MCP `--lock-root` applies even to links recorded in config or tasks.

Tasks with linked repositories keep one authoritative `spec.md` in the owning repository, and optional `repos` references in `meta.json`. A configured alias is stored by name; temporary explicit paths are made relative where possible.

### Cross-repository contracts {#contracts}

Declare a consumer check in the producer's `.keel/config.yaml`. The SDK defines its own gate named `contract`.

```yaml
version: 1
repos:
  - { name: sdk, path: ../sdk }
verify:
  gates:
    - { name: producer, command: npm run check-schema }
contracts:
  - name: public-api
    changes: ["openapi/**"]
    verify: ["self:producer", "sdk:contract"]
```

After editing `openapi/model.json`, preview with `keel verify --git --plan`. It selects the SDK contract even in an unchanged SDK. Remove `--plan` to run the producer first. Consumer checks should read `openapi/model.json` under `KEEL_CONTRACT_ROOT`. For generated files, have the producer gate generate them first instead of testing a previously published version.

- Full runs activate all contracts; incremental runs use producer changes. A repo added solely by a contract runs only the named and required gates. An explicit `--gate` subset does not auto-expand contracts.
- A missing triggered target, missing gate or unsupported required platform fails verification. Other links remain optional. Set `required: true` on a repo for inclusion in every ordinary run, or on a gate to bypass path filtering.
- `self` is the primary repo; other names are direct configured aliases. Consumer contracts never recurse. Root boundaries, gate order and cancellation still apply. Run configured commands only in trusted checkouts.

### Private local config

Create `.keel/config.local.yaml` for machine-specific overrides and add it to `.gitignore`.

```yaml
repos:
  - name: sdk
    path: ../sdk-worktree
verify:
  jobs: 2
memory:
  sources: [../private-exports]
```

Only `repos`, `verify.jobs`, `memory.sources` and `hooks` are allowed. Each hook field overrides its tracked value independently. Repository entries replace paths by matching alias or append new aliases; `jobs` overrides the tracked config; memory sources append with de-duplication. `keel doctor` reports invalid local fields and warns when this file is not ignored in a Git worktree. The local file alone is not a repository marker and cannot bypass `--lock-root`. It stays local: don't commit or archive it. `ablate` and `restore` do not move, archive, or overwrite it.

### Verification gates (`.keel/config.yaml`)

```yaml
version: 1
verify:
  gates:
    - name: typecheck
      command: pnpm typecheck
    - name: api-test
      command: pnpm --filter api test
      paths:
        - packages/api/**
      timeoutMs: 120000
      maxOutputChars: 16000
memory:
  sources: []
```

Invalid or unknown config keys are surfaced by `keel doctor` and fail closed before running gates.

`env` injects a per-gate map of string values into the process environment; names cannot be empty or contain `=` or NUL. `os` may list `windows`, `macos`, `linux`, or `unix` (`macos` and `linux`). Platform exclusions appear in `skipped`; missing a required gate fails verification.

### Memory search (`src/mem.rs`)

`keel mem search` and `keel_mem_search` read selected source documents in a bounded pool of standard-library threads. Eligible turns contribute term frequencies and lengths, then matching turns receive BM25-style IDF and length-normalized scores with small bonuses for terms close together, exact quoted phrases, and recency. All-scope searches retain the project boost and existing echo/active-session exclusions. Sorting uses stable document and turn tie-breakers; no persistent index, embeddings, or network calls are used.

Matching starts at words (prefixes are allowed), splits identifiers and paths while keeping their intact form, and uses overlapping CJK bigrams. Snippets center on a dense hit region, remove Markdown escapes, decode common and numeric HTML entities, and collapse whitespace. JSON `score` remains numeric, but is not comparable to the old linear score. `matches` reports sorted half-open Unicode scalar ranges `[start, end)` within the cleaned `snippet`, merging overlaps and adjacent matches. An emoji such as `🚀` counts as one scalar; combining marks count separately. In JavaScript, extract a range with `Array.from(snippet).slice(start, end).join('')`, not `snippet.slice(start, end)` (which uses UTF-16 code units).

Use CLI `--since` (UTC date, RFC 3339, or a duration with one of `s/m/h/d/w`), `--role user|assistant|artifact`, and `--per-session N`; the MCP equivalents are `since`, `role`, and `perSession`. Missing transcript timestamps fall back to the source file modification time. The default remains one result per session.

Linked memory searches the selected repository set and de-duplicates sessions. Project attribution can use session metadata and structured evidence such as a tool's working directory or file paths; simply mentioning a repository in chat does not make it a match. One session is not duplicated for each attributed project.

Linked Keel/custom hits and session summaries include `root`, the repository whose configuration selected the document. Pass it to `mem show` with `-C` or MCP `root`, including for custom directories outside the repository. The outer response root continues to identify where the query started.

`mem search` and `mem sessions` include Git sibling worktrees for transcript attribution by default. This affects `project`, `linked`, and project boosting in `all`, without scanning sibling worktrees' Keel rule/task artifacts a second time. Use `--no-worktrees` (MCP `includeWorktrees: false`) to turn off the extension. Worktrees outside an MCP `--lock-root` are always excluded.

`keel_context` defaults to `git: true`, `includeBody: true`, `sessionLimit: 5`, and `hotspotLimit: 5`. Set `git: false` to omit Git changes while retaining global rules. The read-only result includes `openTasks`, `changedFiles`, `matchedRules`, `recentSessions`, and `hotspots`; linked `changedFiles` is grouped as `{root, files}`, while `matchedRules` follows `keel_rules_match`. Hotspots belong to the base repository. Without a repository marker it returns `rootFallback: true` and empty collections, without scanning transcripts. Root metadata uses the same JSON and standard `_meta` convention as the other tools.

### External SHA-256 snapshots (`ablate` & `migrate cleanup`)

Both `keel ablate` (`~/.keel-ablate/<repo-hash>/`) and `keel migrate cleanup` (`~/.keel-migrate/<repo-hash>/`) share the same snapshot engine:

1. Rejects symlinks anywhere along workspace or backup paths.
2. Writes and SHA-256 verifies every backup byte outside the repository before mutating any file.
3. Ablation strips Keel guidance blocks and repository hook registrations. Migration cleanup preserves them and removes Trellis blocks and hooks. Neither operation edits global settings.
4. On `restore` / `migrate rollback`, verifies every managed path against post-operation hashes before writing anything back (refusing conflicts unless `--force` is passed).

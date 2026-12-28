# MCP Server

`keel mcp` runs directly inside the single Rust `keel` binary over stdio JSON-RPC 2.0 (`protocolVersion: "2024-11-05"`), exposing **17 tools** with zero external runtime dependencies. Optional remote retrieval adds `keel_code_search` and `keel_code_status`, and `semantic: true` on `keel_mem_search`; see [configuration and privacy](../remote-context.md).

## Multi-repo & MCP aggregator support

A single long-lived `keel mcp` process can safely serve multiple repositories concurrently (e.g. behind Magpie, MetaMCP, OneMCP, or a global Codex config). Every tool accepts an optional `root` parameter.

The root precedence is per-call `arguments.root`, startup `--root`, absolute rules paths when no root was specified, session candidates, then upward discovery. All initialization workspace folders and `rootUri` are considered. Roots-capable clients receive `roots/list` after initialization and on change notifications.

Without a pinned root, absolute rules paths are grouped by their owning repositories. Each project reports `root`, `rootFallback`, `targets`, and `matched`; a single group keeps the existing flat shape. Set `includeLinked` for Git-based rules matching or task reads, `linked` for verification, and `scope: "linked"` for memory search/listing. In all these calls, `repos` can add explicit aliases or paths. A linked verification with no root pin can start with the first IDE workspace folder; this does not remove the explicit-root requirement for ordinary ambiguous writes. `task` refers to a task in the base repository.

Discovery recognizes `.keel/config.yaml` or `.git`, stops at HOME, filesystem root, and `KEEL_CEILING_DIRS`, and never authorizes a write from a bare `.keel/`. `--lock-root` fences the base and every selected repository. Configured or task-linked targets unavailable on this machine may be skipped; explicitly supplied unavailable targets are errors.

`--memory-scope project|linked|all` caps memory access per resolved root. It defaults to `project` with `--lock-root`, otherwise `all`. Also use `--root <dir> --lock-root` to fence repository selection. `project` requires project attribution; `linked` includes configured direct links; `all` allows global search. Restricted modes disallow ad hoc memory repos, environment directories and external custom sources. The ceiling applies to search, sessions, show by ID and context. Attribution applies to whole transcripts, not individual turns of a multi-project conversation.

Use `plan: true` on `keel_verify` for a preview or `record: true` with `task` to save the result of a real run. Reads and pings can finish during verification; mutations and further verifications queue. Match replies by JSON-RPC ID. Supply `gates`, `paths` and `repos` as arrays of nonblank strings; bad inputs are errors rather than broader selections.

Set [`outputMode`](../compact-verify.md) to `compact`, `full` or `failures-only` for measured gates. Omit it for the default tail without Compact recording. All three explicit modes can store original output locally as plain text, including secrets. Set `KEEL_COMPACT_STORAGE=counts` or `off` in the MCP server environment before sensitive work. Only saved output has an `outputId`; read it with `keel output show <id>` in that gate's repository. MCP runs configured gates only, not arbitrary commands.

The tool's JSON text payload retains `root` and `rootFallback`; former arrays are in `items`. The outer MCP tool result exposes those fields only inside its standard `_meta` object (for example, `"_meta": {"root": "/path/to/project", "rootFallback": false}`). If root resolution fails, the tool error returns `"_meta": {"root": null}`. Cancel verification with `notifications/cancelled`; only the gate process trees started for that verification are stopped.

## Exposed tools (17)

| Tool | Parameters | Purpose |
| --- | --- | --- |
| `keel_rules_list` | `{ root? }` | List all rules under `.keel/rules/` |
| `keel_rules_match` | `{ paths?, git?, includeLinked?, repos?, includeGlobal?, includeBody?, root? }` | Pull rules matching paths or current git diff |
| `keel_rules_show` | `{ id, root? }` | Read rule metadata and body by exact ID |
| `keel_rules_add` | `{ id, summary, severity?, paths?, body?, force?, root? }` | Add a scoped invariant, guideline, or ADR |
| `keel_rules_check` | `{ stale?, root? }` | Validate frontmatter/IDs and optionally flag stale/long rules |
| `keel_task_list` | `{ status?, includeArchived?, includeLinked?, repos?, root? }` | List active (and optionally archived) tasks |
| `keel_task_create` | `{ title, slug?, repos?, root? }` | Create task directory with `meta.json` and `spec.md` |
| `keel_task_show` | `{ id, includeLinked?, repos?, root? }` | Read task metadata and full `spec.md`, including optional `openQuestions` |
| `keel_task_update` | `{ id, action: "done"\|"reopen"\|"archive"\|"link"\|"unlink", repos?, root? }` | Update or archive a task; `done` returns `distillHint` and optional `openQuestionsHint` |
| `keel_verify` | `{ gates?, git?, staged?, base?, plan?, record?, outputMode?, failFast?, jobs?, linked?, repos?, task?, root? }` | Run configured gates with timeout and output-cap protection |
| `keel_context` | `{ git?, paths?, task?, includeLinked?, repos?, includeBody?, sessionLimit?, hotspotLimit?, root? }` | Read an agent's startup summary, including `task.openQuestions` when available |
| `keel_hotspots` | `{ commits?, limit?, root? }` | Rank existing files by recent bugfix churn |
| `keel_mem_search` | `{ query, intent?, source?, scope?, repos?, limit?, excludeSession?, includeActive?, since?, role?, perSession?, includeWorktrees?, root? }` | Find the best match per session across 7 local sources |
| `keel_mem_sessions` | `{ source?, scope?, repos?, limit?, includeWorktrees?, root? }` | List recent local sessions sorted by mtime |
| `keel_mem_show` | `{ sessionId, limit?, around?, before?, after?, scope?, includeWorktrees?, root? }` | Read turns from a specific memory session |
| `keel_code_search` | `{ query, paths?, limit?, maxChars?, lexical?, deep?, noSync?, includeLinked?, repos?, root? }` | Semantic/lexical code search merging opt-in remote index with local worktree edits |
| `keel_code_status` | `{ root? }` | Read opt-in remote context indexing status and freshness |

Linked `keel` and `custom` hits and sessions include an owning `root`. Pass it with the returned ID to `keel_mem_show`, including when the custom memory file lives outside that repository.

For search and session listing, `source: "keel"` selects `.keel/` tasks and rules. An unknown source returns a tool error. In search, `excludeSession` matches a full session ID, its suffix, or part of a transcript filename stem. `includeActive: true` ignores the MCP process's `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, and `CODEX_THREAD_ID` environment variables without overriding `excludeSession`.

`rules match --body` (MCP `includeBody: true`) adds the trimmed rule text after the YAML frontmatter, including in multi-repository groups. Omit it to keep the existing compact summaries. `rules show <id>` always returns metadata and body for an exact ID; missing or ambiguous IDs fail.

MCP `keel_task_update` actions `link` and `unlink` require a nonempty `repos` array. Link validates the target repository, respects the MCP root lock, and de-duplicates aliases and paths by canonical repository. Unlink accepts a saved alias or matching path even if the checkout is gone. Both update `meta.json` only, not the editable `spec.md`.

`mem search` and `mem sessions` include Git sibling worktrees for transcript attribution by default. This affects `project`, `linked`, and project boosting in `all`, without scanning sibling worktrees' Keel rule/task artifacts a second time. Use `--no-worktrees` (MCP `includeWorktrees: false`) to turn off the extension. Worktrees outside an MCP `--lock-root` are always excluded.

`keel_context` defaults to `git: true`, `includeBody: true`, `sessionLimit: 5`, and `hotspotLimit: 5`. Set `git: false` to omit Git changes while retaining global rules. The read-only result includes `openTasks`, `changedFiles`, `matchedRules`, `recentSessions`, and `hotspots`; linked `changedFiles` is grouped as `{root, files}`, while `matchedRules` follows `keel_rules_match`. Hotspots belong to the base repository. Without a repository marker it returns `rootFallback: true` and empty collections, without scanning transcripts. Root metadata uses the same JSON and standard `_meta` convention as the other tools.

## Client configuration

### Codex CLI (global)

```sh
codex mcp add keel -- keel mcp
```

### Standard `mcpServers` JSON (Claude Code, Antigravity, OpenCode, Cursor)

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

To lock an instance to a single repository:

```json
{
  "mcpServers": {
    "keel": {
      "command": "keel",
      "args": ["mcp", "--root", "/absolute/path/to/your-project", "--lock-root"]
    }
  }
}
```

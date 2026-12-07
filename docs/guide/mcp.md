# MCP Server

`keel mcp` runs directly inside the single Rust `keel` binary over stdio JSON-RPC 2.0 (`protocolVersion: "2024-11-05"`), exposing **13 tools** with zero external runtime dependencies.

## Multi-repo & MCP aggregator support

A single long-lived `keel mcp` process can safely serve multiple repositories concurrently (e.g. behind Magpie, MetaMCP, OneMCP, or a global Codex config). Every tool accepts an optional `root` parameter.

The root precedence is per-call `arguments.root`, startup `--root`, absolute rules paths when no root was specified, session candidates, then upward discovery. All initialization workspace folders and `rootUri` are considered. Roots-capable clients receive `roots/list` after initialization and on change notifications.

Without a pinned root, absolute rules paths are grouped by their owning repositories. Each project reports `root`, `rootFallback`, `targets`, and `matched`; a single group keeps the existing flat shape. Set `includeLinked` for Git-based rules matching or task reads, `linked` for verification, and `scope: "linked"` for memory search/listing. In all these calls, `repos` can add explicit aliases or paths. A linked verification with no root pin can start with the first IDE workspace folder; this does not remove the explicit-root requirement for ordinary ambiguous writes. `task` refers to a task in the base repository.

Discovery recognizes `.keel/config.yaml` or `.git`, stops at HOME, filesystem root, and `KEEL_CEILING_DIRS`, and never authorizes a write from a bare `.keel/`. `--lock-root` fences the base and every selected repository. Configured or task-linked targets unavailable on this machine may be skipped; explicitly supplied unavailable targets are errors.

The tool's JSON text payload retains `root` and `rootFallback`; former arrays are in `items`. The outer MCP tool result exposes those fields only inside its standard `_meta` object (for example, `"_meta": {"root": "/path/to/project", "rootFallback": false}`). If root resolution fails, the tool error returns `"_meta": {"root": null}`. Cancel verification with `notifications/cancelled`; only the gate process trees started for that verification are stopped.

## Exposed tools (13)

| Tool | Parameters | Purpose |
| --- | --- | --- |
| `keel_rules_list` | `{ root? }` | List all rules under `.keel/rules/` |
| `keel_rules_match` | `{ paths?, git?, includeLinked?, repos?, includeGlobal?, root? }` | Pull rules matching paths or current git diff |
| `keel_rules_add` | `{ id, summary, severity?, paths?, body?, force?, root? }` | Add a scoped invariant, guideline, or ADR |
| `keel_rules_check` | `{ stale?, root? }` | Validate frontmatter/IDs and optionally flag stale/long rules |
| `keel_task_list` | `{ status?, includeArchived?, includeLinked?, repos?, root? }` | List active (and optionally archived) tasks |
| `keel_task_create` | `{ title, slug?, repos?, root? }` | Create task directory with `meta.json` and `spec.md` |
| `keel_task_show` | `{ id, includeLinked?, repos?, root? }` | Read task metadata and full `spec.md` |
| `keel_task_update` | `{ id, action: "done"\|"reopen"\|"archive", root? }` | Update or archive a task; `done` returns `distillHint` |
| `keel_verify` | `{ gates?, git?, staged?, base?, failFast?, jobs?, linked?, repos?, task?, root? }` | Run configured gates with timeout and output-cap protection |
| `keel_hotspots` | `{ commits?, limit?, root? }` | Rank existing files by recent bugfix churn |
| `keel_mem_search` | `{ query, source?, scope?, repos?, limit?, excludeSession?, includeActive?, since?, role?, perSession?, root? }` | Find the best match per session across 7 local sources |
| `keel_mem_sessions` | `{ source?, scope?, repos?, limit?, root? }` | List recent local sessions sorted by mtime |
| `keel_mem_show` | `{ sessionId, limit?, root? }` | Read turns from a specific memory session |

For search and session listing, `source: "keel"` selects `.keel/` tasks and rules. An unknown source returns a tool error. In search, `excludeSession` matches a full session ID, its suffix, or part of a transcript filename stem. `includeActive: true` ignores the MCP process's `KEEL_MEM_EXCLUDE_SESSION`, `CLAUDE_SESSION_ID`, and `CODEX_THREAD_ID` environment variables without overriding `excludeSession`.

## Client configuration

### Codex CLI (global)

```sh
codex mcp add keel -- keel mcp
```

### Standard `mcpServers` JSON (Claude Code, Cursor, OpenCode, Antigravity)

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
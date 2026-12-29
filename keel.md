<!-- KEEL:START -->
# Keel Engineering Context

Start unfamiliar sessions with `keel_context` (`keel context`). Pass the absolute target repository as `root` (CLI `-C`), especially on shared hosts. Recheck the root after switching repositories or resuming from a summary.

## Code discovery: Keel first

When remote semantic context is configured and permitted, **call `keel_code_search` (`keel code search`) first** for intent, architecture, cross-file flows or unfamiliar code. Do not start with `rg`, `grep`, globs or bulk file reads. If the MCP tool is missing, use the CLI.

- **Find behavior:** put the question in `query` (required). Example: `{"root":"/repo","query":"Where are failed jobs retried?","paths":["src/**"]}` or `keel -C /repo code search "Where are failed jobs retried?" --path "src/**"`.
- **Locate a known symbol:** `{"root":"/repo","query":"retryJob","lexical":true,"noSync":true}` or `keel -C /repo code search retryJob --lexical --no-sync`. `lexical` selects keyword search; `noSync` skips the usual pre-query sync. The query still goes to the server.
- **Narrow results:** `paths` (repeat `--path`) filters hits by repo-relative globs, not what gets synced. `limit` (`--limit`, default 8) caps hits; `maxChars` (`--max-chars`) bounds response size. For cross-repo search use `includeLinked: true` (`--linked`) or `repos: ["api"]` (`--repo api`, repeatable).
- **Verify locally:** inspect the returned paths, symbols and line ranges; pass these to any delegated agent. Use `rg` directly only for exact literals, regexes or non-code configuration. After discovery, use targeted reads and `rg` to inspect context and enumerate call sites.
- **Handle gaps:** always search during `freshness: "indexing"`; use valid hits immediately. Never poll or wait for `ready`. Check `keel_code_status` (`keel code status`) only to diagnose gaps. If remote search is disabled, disallowed, unreachable or incomplete, state the reason and supplement with targeted local search. An empty result is not proof of absence.

## Engineering workflow

Before non-trivial edits, use `keel rules match --body <paths...>` or `keel rules show <id>` for the full constraints. Record multi-step contracts with `keel task create` and retrieve past decisions with `keel mem search`.
For multi-repo work, use `.keel/config.yaml` `repos` or repeat `--repo`; use `--linked`, `--scope linked`, or `keel verify --task <id>` as appropriate. Keep one task spec.
Run `keel verify` before finishing. Check coverage and gaps separately from pass/fail; `--staged` selects paths, not an isolated snapshot. After fixing a non-obvious cause, prefer a verification gate; otherwise record a scoped rule with `keel rules add`. Keel does not prescribe how your agent schedules work.

When unsure, check code, Keel context and memory first. Use `keel-align` to ask only about unresolved choices and recommend defaults. Lead with your judgment in the user's language. Challenge faulty premises. Skip pleasantries and templates. Diagram complex flows, architectures or tradeoffs (terminal ASCII, document Mermaid). Report verification evidence, gaps and risks plainly.
<!-- KEEL:END -->

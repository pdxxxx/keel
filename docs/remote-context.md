# Opt-in remote context (v1)

Keel is a Rust CLI/MCP client. Nothing installs host hooks,
intercepts tools, registers agents, or contacts a service until a URL and key
are configured and context is enabled. Existing local memory search is unchanged.

## Configuration

Configuration merges individual fields in this order, highest priority first:

1. `KEEL_CONTEXT_URL` / `KEEL_CONTEXT_KEY`.
2. Repository `.keel/config.local.yaml`.
3. `KEEL_CONTEXT_CONFIG`, if set, selects the sole user configuration file.
   Otherwise Windows loads `%USERPROFILE%/.config/keel/context.yaml`, then
   `%APPDATA%/keel/context.yaml` (APPDATA wins field by field). Other platforms
   load `$HOME/.config/keel/context.yaml`.
4. Repository `.keel/config.yaml` contains non-secret defaults only.

User and repository-local example:

```yaml
context:
  url: https://context.example.com
  key: replace-with-server-issued-key
  enabled: true
  syncMem: project
  watch: true
```

`timeoutMs` is optional in user or repository-local settings (1–120000 ms).
Omit it to use the code-search deadlines below and the 60s default for other
requests, including semantic memory search. An explicit value can shorten but
never extend a code-search deadline. In particular, `timeoutMs: 60000` caps Deep
at 60s; it is **not** the same as omitting the setting.

With a user-configured URL and key, [Compact aggregate reporting](./compact-storage.md#automatic-and-manual-sync)
defaults to on for registered workspaces. Add `compactAutoSync: false` under
`context` in user settings to disable it. Repository-local settings may
disable reporting, not opt users back in. This is independent of `watch`
and `syncMem`. No command text or output is sent by reporting.

Shared example:

```yaml
context:
  ignore: ['generated/**', 'private/**']
  maxChars: 12000
  syncMem: project
  watch: true
```

`context.key` and `context.url` in shared configuration are hard errors, even
when overridden. Doctor validates the stack without printing secret values.
Secret configuration files and their ancestors must not be symbolic links or
Windows reparse points. Keep `.keel/config.local.yaml` gitignored. User configuration
is not a repository marker and is not managed by ablation or migration.

## Commands and MCP

```text
keel code search "where are authorization decisions made" --limit 8 --max-chars 12000
keel code search "how does retry state survive a restart" --deep
keel code search "retry policy" --linked --repo other --path 'src/**' --lexical
keel code status
keel index sync --code-only
keel index sync --mem-only
keel index watch
keel mem search "previous retry decision" --semantic
keel code search "retry policy" --no-sync
keel mem search "previous retry decision" --semantic --no-sync
```

MCP adds `keel_code_search` and `keel_code_status`; `keel_mem_search` accepts
`semantic: true`. Root locks and linked selection apply before network access.

| Code search | CLI / MCP | Client deadline | Service total (default) | Planner / rerank (defaults) |
| --- | --- | ---: | ---: | ---: |
| Lexical | `--lexical` / `lexical: true` | 8s | 5s | No model calls |
| Auto | Neither flag | 50s | 45s | 15s / 25s |
| Deep | `--deep` / `deep: true` | 120s | 110s | 40s / 60s |

Lexical and Deep are mutually exclusive. The client deadline runs from search
start through remote retrieval, including any retry without an expired snapshot.
Local matching and hydration can still finish after that deadline. Server limits
are tenant-configurable. Auto and Deep start recall for the original query in
parallel with planning. A planner timeout does not rule out reranking.

Search immediately even when `freshness` is `indexing`. With a cached snapshot,
code retrieval starts alongside a best-effort refresh. Without one, the client
first attempts a sync. Code catch-up shares a 400 ms budget across repositories,
not the full retrieval deadline. Local edits are searched in either case.
CLI and MCP searches attempt catch-up and continue with warnings if syncing fails.
`--no-sync` (CLI) or `noSync: true` (MCP, default false) skips only this query's
catch-up and sends the cached snapshot ID immediately. It does not disable a
running background Watch; use it for repeated queries when Watch is already
maintaining the index. On the CLI, memory `--no-sync` requires `--semantic`;
ordinary local memory search remains unchanged.
Semantic memory search falls back to streaming local search when unconfigured
or offline. MCP fallback includes `mode: local` and `degradedReason`; CLI warns
on stderr. Remote memory results are repository-attributed, never global sessions.

Code-search JSON, MCP and human output report `planCacheHit` (false when
unavailable). Plans are cached on the service for 300s by default, unless the
tenant changes the TTL or disables caching with zero. When available, results
include server `timingsMs` (`planMs`, `rawRecallMs`,
`recallMs`, `rerankMs`, `totalMs`) and `stageOutcomes`. The latter is an array
of validation, planner, recall and rerank records with `stage`, `outcome`,
`durationMs` and `reason`. Skipped stages can have null durations. Overlapping
stages do not add up to wall time. `clientTimingsMs` measures sync, hydration
and total time on the client.

Inspect stage reasons to distinguish `llm_timeout` from `llm_capacity`, or
`database_timeout` from `database_error` during recall. A service-wide request
deadline is reported as `search_timeout` in `degradedReason` on local fallback;
an unreachable service or client-side timeout reports `remote_unavailable`.
Older services can omit timings and stages. Human output also shows mode,
freshness, file/line ranges, symbol, reason, active invariant IDs, local excerpts
and stale-index warnings. JSON keeps its structured result and character budget.
Index sync preserves the server's optional
`code.unchanged` flag and prints an explicit unchanged-snapshot summary.

`keel code status` / `keel_code_status` include `configSource: {url, key}` using
only `env`, `local`, `user`, or `none`. These identify the winning layer for each
field independently, never the URL, credential or config-file path. Both Windows
user paths and `KEEL_CONTEXT_CONFIG` count as `user`; an explicitly empty override
still identifies its supplying layer. Disabled/unconfigured status also reports
sources without making a network request.

```text
configuration -> selected canonical roots -> incremental manifests / redacted turns
              -> Bearer-authenticated HTTP -> index pointers
              -> local disk + active invariant IDs + best-effort Git hotspots
```

Each workspace key is lowercase SHA-256 of the canonical POSIX root path. No
device identifier is generated or transmitted. Linked targets must share an
endpoint and key; ambiguous multi-repository hits without a workspace key fail.
HTTP redirects are not followed; response bodies are bounded and errors omit
remote bodies and credentials.

## Sync and privacy

Code scanning respects `.gitignore`, `.keelignore`, and `context.ignore`. Links,
binary/non-UTF-8 files, files over 2 MiB, `.git`, `.keel`, `target`, `node_modules`,
`.env*`, `.pem`, and `.key` are excluded from code upload. Missing blobs use gzip
JSON and base64; mtime/size avoid rehashing unchanged files.

`syncMem: off` sends no memory. `keel_only` sends task/rule text artifacts.
`project` includes other `.keel` text artifacts and only transcripts accepted
by existing repository attribution, without sibling-worktree expansion or custom
global sources. Repository-local secret configuration, key files, links, binary
artifacts, artifacts over 2 MiB and `context.ignore` matches are excluded.
Titles and every turn are redacted for common API keys, GitHub
tokens, AWS access IDs, Bearer values, and private-key blocks. Redaction is a
best-effort pattern filter, not a guarantee against every possible secret format.

Per-session turn and byte-offset cursors and file metadata live outside the
repository under the user cache directory (`LOCALAPPDATA` on Windows,
`XDG_CACHE_HOME` or `~/.cache` elsewhere). State is isolated by endpoint/key hash
and workspace key, written atomically, and never stores transcript text or keys.
Changed transcripts are rechecked for attribution; JSONL tail parsing seeks to
the previous complete-line boundary. Truncation resets the cursor.

MCP runs a separate notify thread with 200 ms edit debounce over the repository
and existing transcript directories, plus a 30-second catch-up interval for newly
created sources. Every upload still rechecks attribution. Watching does not own MCP input or verification locks.
Closing stdin stops and joins all watchers; an in-flight synchronous request may
finish at its configured timeout. Foreground watch runs until interrupted.

Shared/aggregated MCP hubs use four bounded remote-tool workers for code search,
code status and semantic memory search. Additional remote calls queue without
blocking pings, local tools or verification. Responses may arrive out of order;
clients must correlate JSON-RPC IDs. Cancellation skips queued work and checks
between scanning, sync, retrieval and hydration steps; cancelled responses are
discarded. EOF cancels outstanding remote calls and joins their workers. A request
already inside synchronous HTTP can take up to its effective timeout to finish;
cancellation does not undo uploads the service already accepted.

A hub launched outside any repository attaches watchers dynamically for valid
per-call roots as well as its default root. The eight-root LRU pool refreshes
recently used roots, stops evicted watchers without blocking the event loop, and
joins all active/retired watchers on shutdown. Retiring threads and pending root
touches are each capped at eight to bound rapid root churn. Unmarked roots, HOME,
user-config directories and out-of-lock roots cannot be watched. Sync locks are
per canonical repository, so independent repositories sync concurrently; a second
sync of the same root warns and skips rather than waiting. `noSync` still skips
only query catch-up, not these independent watchers.

Hydration rejects absolute, parent, drive, and linked paths, reads exact line
ranges, marks changed blobs stale, and caps the compact JSON result at maxChars,
including root metadata. Excerpts are shortened and trailing hits dropped to fit.
Optional diagnostics can be omitted to preserve space for a hit. Character
budgets smaller than the response metadata produce an explicit error. Human-readable
YAML formatting and MCP transport framing are not included. Missing or unsafe hits
are skipped with warnings. No server-provided text is used as local source.

## Worktree lifecycle and cleanup

Sync requests include `isWorktree` and, for Git repositories, `commonRootHash`
(SHA-256 of the canonical Git common directory). Main checkouts and linked
worktrees have distinct workspace keys but share this family identifier.
Non-Git Keel repositories send `isWorktree: false` without a family identifier.
Linked worktree memory uploads use only their own artifacts and directly attributed
sessions, with sibling expansion disabled. Main-checkout sync retains the existing
project-only behavior; ordinary local memory-search worktree options are unchanged.

An unlocked MCP watcher (`context.watch` defaults to true) or an explicit
`keel index watch` monitors Git's common worktree registry independently of
code uploads. It works from the main checkout or a linked worktree, including
when the watched worktree itself disappears. No new sibling is uploaded merely
because it was discovered. Desktop's dedicated launcher and `mcp --lock-root`
do not start family cleanup. No listener runs after the host exits.

Keel watches the common directory and its `worktrees` entries, checks Git on
startup and every 15 seconds for missed events, and refreshes the device's
family list on changes or every five minutes. A candidate must be a remote
worktree in that family, no longer live or locked in Git, with its entire local
directory missing on a verified volume. After a three-second grace period Keel
checks again from the main checkout, then requests a conditional deletion
using the listed `pruneRevision`. Changes, conflicts and failed requests retain
the cache. A retry starts from a fresh listing. Services without revisions are
never sent an unconditional deletion by a watcher. The watcher does not depend
on indexing progress, code edits or a successful sync.

Explicit `keel index sync` in the main checkout also best-effort prunes stale
siblings after a successful sync. This immediate CLI path uses revisions when
available and supports legacy DELETE otherwise. Successful deletions appear
under `prunedWorktrees`; failures appear under `pruneWarning`. Nested Keel
projects absent from the Git registry never auto-prune. Search catch-up does
not perform cleanup. Updated servers retain already reported Compact counters
for a rolling 90 UTC days; deleting an index cannot recover previously lost data.

```text
keel index prune --dry-run
keel index prune
keel index prune --all-missing --dry-run
```

Explicit pruning defaults to remote worktrees whose local repository no longer
exists or has lost its repository marker. `--all-missing` also includes missing
main repositories. `--dry-run` previews without server deletes, cache writes or
cache deletes. JSON and text output list `dryRun`, `prunedWorkspaces`,
`prunedLocalCaches`, `skippedUnmounted`, and warnings. Only the selected endpoint/key
cache directory is scanned; orphan hash-named JSON files are removable, but the
current workspace cache is always retained. Repository files are never removed.

Windows checks the fixed drive and cached volume serial; UNC paths and symbolic-link/reparse paths are
retained. Unix sync records the filesystem device and mount root in the local
cache, and pruning verifies they still match. Without that history, Unix pruning
only trusts an existing immediate parent that also contains the current repository
on the same filesystem. Other uncertain locations are reported in
`skippedUnmounted`, not guessed missing. Reconnect volumes and sync before retrying.
Incomplete, malformed or failed workspace listings never authorize orphan-cache
cleanup. Successful server deletion precedes local cache removal.

## Verification

`tests/context_client.rs` uses only an in-process loopback HTTP server, isolated
HOME/cache roots, and real CLI/MCP subprocesses. No live service, credentials,
LLM calls, or external network is needed for tests.

# Changelog

## 5.3.1 - 2027-01-02

- Compact recognizes explicit Node.js spec and TAP reporters before or after `--test`, including timeout and shard options. Custom reporters and reporter destinations retain their original output.
- Human-readable pytest traceback and color options and Cargo/libtest pretty output now work in both the runner and display pipelines.

## 5.3.0 - 2027-01-02

- Compact recognizes more PowerShell display pipelines, including literal filters, file tables, and finite build and test output. It checks the recovery hint cost before shortening buffered text.
- Read numbered source from supported Python and Node.js snippets. Keep file boundaries, signatures and original line numbers. Recover a specific range with `keel output show <id> --file src/main.rs --lines 40:55`.
- Ripgrep and Git search keep columns, statistics and revision prefixes. GitHub CLI views, including supported raw file requests, record aggregate counts only. OpenCode users can refresh an existing plugin with `keel compact init --host opencode`.

## 5.2.0 - 2027-01-02

- Compact now filters the final text of supported display pipelines. PowerShell applies `Select-Object` and `Out-String` first. Common `head`, `tail` and `cat` pipelines are supported too.
- Read selected source lines with `Get-Content` and compact process tables with `Get-Process`. Keel preserves the native exit status on supported PowerShell pipelines. Process tables contribute aggregate counts only.
- Keep ripgrep context with its matches and Git edits with their hunk locations. The `git diff --numstat | Out-String` view can fold repeated directory prefixes while preserving every count. Recover eligible text after selection with `keel output show <id> --full`.

## 5.1.0 - 2027-01-01

- Compact uses one built-in policy. Remove old `compact.toml` files and Compact environment overrides from setup instructions. Use `keel run --full -- …` for uncaptured commands. Recovery is available through the CLI, and the standard MCP catalog contains 17 tools.
- Recover eligible output from compressed SQLite records using the same short IDs. The first successful write migrates the previous ledger. Older clients cannot read the new cache. Automatic cleanup enforces 24 hours, 1,024 entries and a combined 256 MiB of original data.
- Sorted ripgrep results, file lists and successful Cargo suites are shorter. Windows shell rewriting respects calculated properties and built-in file aliases. New filters cover Podman, OpenShift, Deno, Swift, PHPUnit and additional tools.

## 5.0.0 - 2026-12-31

- **Compact now defaults to `compact`.** Whole-output filters summarize Git, search and file listings, multi-language builds, tests and lint, DevOps and CI output, and large JSON. A generic fallback folds noise and groups similar error signatures. Add custom filters in `compact.toml`. The 4.13 profiles `safe`, `balanced` and `aggressive` retain lossless, reversible abbreviations for search and Git records. Use `full` for passthrough.
- **Preview shell changes offline** with `keel rewrite`. The shared lexical engine handles `ENV=VAL`, `cd dir &&`, `&&`, `;`, `||`, `2>&1` and PowerShell syntax. Blacklist rules skip recognized interactive, machine-readable and already wrapped commands.
- **Windows** resolves recognized npm, pnpm, yarn and npx shims directly to `node`. Other `.cmd` and `.bat` launchers use `cmd.exe /d /s /c` with extensions enabled and delayed expansion off. Filtered children run in a Windows Job Object.
- **Recover saved output** with a unique prefix of at least 8 lowercase hex characters in `keel output show`. The LRU cache defaults to 256 MiB (`max_cache_mb` or `KEEL_COMPACT_MAX_CACHE_MB`). When a transcript is saved, `compact` prints a one-line stderr hint on truncation or command failure. Set `footer = false` in `compact.toml` to hide it.
- **Opt in without a config file** using `keel compact init [--global|--local] [--host <list|all>] [--dry-run] [--status] [--uninstall] [--replace-rtk]`. It detects hosts globally by default and supports Claude Code (Bash and PowerShell by default), Codex, Antigravity, OpenCode (one V1 + V2 plugin), Cursor and Gemini CLI. Explicit `--replace-rtk` backs up matching JSON settings before replacing competing RTK hooks.

## 4.12.0 - 2026-12-31

- Compact groups repeated paths in `rg` matches and context lines. It keeps line and column numbers, separators, and the full text of each match and context line.
- Short Git status groups shared directories while keeping both status columns. Compact diffs keep changed lines and hunk headers, and diffstats can shorten padding and repeated bars.
- Go test summaries and routine logs can share a prefix. Package names, timings, cached results, warnings, and execution markers stay visible. Native binaries and Desktop bundles are available again for Apple Silicon.

## 4.11.1 - 2026-12-30

- Global guidance now points to the host's user directory instead of looking for `keel.md` in every checkout. Orca worktrees no longer need a project file to load user guidance. Project references stay relative.
- For Magpie, choose the shared `magpieInstructions` or the host-specific `magpieHostInstructions` returned by `keel update --global --host codex --dry-run --json`. Keel leaves Magpie-managed entries untouched.
- This release includes binaries and Desktop bundles for Windows x64, Intel Macs, and Linux x64 and ARM64. On Apple Silicon, build 4.11.1 with Cargo or keep using 4.11.0.

## 4.11.0 - 2026-12-29

- Unlocked MCP sessions and `keel index watch` detect removed Git worktrees independently of code sync. After a three-second grace period the watcher rechecks the checkout and requests a revision-guarded deletion. If the server lacks revisions, the watcher skips automatic deletion.
- Updated servers keep reported Compact counters for the rolling 90 UTC days after worktree removal. Re-registering the same device and workspace key resumes those counters without counting repeated snapshots twice.
- `keel init` and `keel update` move project guidance to `keel.md` and leave a short reference in managed host files. Use `keel update --global --host codex --dry-run` to preview user guidance; `claude` and `antigravity` are also supported. Magpie-owned entry files stay under Library control.

## 4.10.0 - 2026-12-28

- Install a native Claude Desktop extension from the matching `.mcpb` release asset, or preview direct setup with `keel -C <repo> desktop install --global --dry-run`. Use one method per installation.
- The desktop launcher locks MCP to the chosen host project with project-scoped memory. In Chat and local Cowork, omit `root` instead of passing a guest mount path. No background watcher starts on connection.
- Local Desktop Code uses the shared Claude Code hook configuration. Select `--host claude-desktop-code` for that alias; add `--powershell` on an explicit Compact install to opt into PowerShell alongside Bash without changing trust.
- Check `keel desktop status --probe` or `keel doctor --global --probe` for registration and diagnostic evidence. An in-process stdio check does not establish an active desktop session.

## 4.9.0 - 2026-12-28

- Code search now gives Lexical, Auto and Deep distinct remote deadlines of 8, 50 and 120 seconds. Shorter explicit `context.timeoutMs` settings still apply.
- With the updated server, Auto and Deep run original-query recall alongside planning. A slow planner no longer prevents reranking the original candidates. Lexical never calls the model.
- CLI and MCP results show planner-cache reuse and per-stage timings and reasons when the server supplies them. Distinguish provider timeouts, capacity limits, database problems and local-only fallback.
- Searches continue during indexing, with bounded refresh and local worktree checks. Use `--lexical --no-sync` for quick exact lookups or `--deep` for difficult multi-file questions.

## 4.8.0 - 2026-12-28

- Add native Antigravity session reminders and optional `run_command` compression. Claude Code, Codex and Antigravity share the same developer and operations checks. Claude Code also supports an existing `bypassPermissions` mode. Keel never changes permissions or trust.
- Inspect registrations, Codex trust records, MCP configuration, the current executable and automatic reporting with `keel doctor --global`. Add `--probe` for a live tool listing on supported local Magpie routes.
- Preview installation or repair with `keel hook install --global --host codex,claude,antigravity --compact --with-reminder --dry-run`. Omit `--dry-run` to apply. Review the wrapped command in each host; non-interactive sessions can decline it.
- Compact automatically reports only aggregate counters to trusted user-configured services. Registered projects sharing a destination are batched in the background at five-minute intervals, including eligible pending counts from the last 90 UTC days. Set `KEEL_COMPACT_AUTO_SYNC=off` or `context.compactAutoSync: false` to opt out. No command text, local path or output is uploaded.

## 4.6.0 - 2026-12-27

- Expand opt-in Codex Compact to more Git, search, build, test and lint commands. Supported forms include quoted filters, relative paths with spaces and Windows path separators.
- Add selected Docker, Compose, Podman, Kubernetes, Helm, systemd, CI and infrastructure checks. Log queries require explicit line limits. Follow mode, deployment commands, credential reads and machine-output flags are not automatically wrapped.
- Shorten aligned tables without dropping rows and fold adjacent repeated service messages while keeping the first and last timestamps. Recognized failures, warnings and skip markers remain visible.
- Recognized operations views record counts by default, not plaintext transcripts. Set `KEEL_COMPACT_STORAGE=full` to retain eligible originals or `off` to disable recording. This does not redact displayed output.

## 4.5.0 - 2026-12-27

- Search while indexing. CLI and MCP combine remote results with local edits, check moved symbols against current files, and drop deleted or excluded paths. Temporary outages return labeled local matches; authorization failures remain errors.
- Use `--lexical --no-sync` for exact lookups without uploading, or `--deep` (MCP `deep: true`) to allow more model time on a compatible server. Interrupted uploads can resume for the same manifest.
- Preview opt-in Codex command compression with `keel hook install --host codex --compact --dry-run`. Review the updated command and hook trust in Codex. Keel never answers `PermissionRequest` or changes trust settings.
- Expand supported developer commands across Git, Cargo, Python, Node, Go, .NET, Bun, Deno and ripgrep. Windows package-manager scripts are not automatically wrapped. Eligible output is stored locally in plain text by default; set `KEEL_COMPACT_STORAGE=off` for sensitive commands.

## 4.4.0 - 2026-12-26

- Summarize noisy command output with `keel run --compact -- …` or filter stdin with `keel compact --format …`. Use `--compact` or `--failures-only` with `keel verify`, or set `outputMode` on the `keel_verify` MCP tool.
- Find saved output with `keel output list` and recover it with `keel output show <id> --full` without rerunning the command. `keel gain` reports local savings. Only `keel gain --sync` sends aggregate usage, never transcripts.
- **Storage:** Eligible output is saved locally as unredacted plain text with ordinary filesystem permissions and no size quota. Set `KEEL_COMPACT_STORAGE=counts` or `off` before sensitive commands.
- Opt into Compact for Claude Code Bash separately from reminder hooks. Use the explicit runner in Codex.
- Resolve temporary directory aliases in test fixtures and verify native Apple Silicon and Intel binaries with the same packaging workflow in CI and releases.

## 4.3.1 - 2026-12-25

- Add conditional semantic code-search guidance to opt-in hook reminders when remote context is locally enabled. Hook emission remains read-only, network-free and fail-open; pure-local output and reminder opt-outs are unchanged.
- Include optional semantic-search guidance in managed AGENTS/CLAUDE blocks while keeping exact literals, call sites and surrounding context suitable for local file tools.
- Isolate hook integration tests from host user configuration and cover native payloads, configuration layers, byte-identical local output and zero network/file mutations.

## 4.3.0 - 2026-12-25

- Include Git worktree identity (`isWorktree`, `commonRootHash`) in remote code and memory synchronization.
- Automatically prune disappeared sibling worktrees after main-repository sync, protecting current workspaces, main checkouts, live Git roots and unavailable volumes.
- Preview or clean missing remote workspaces with `keel index prune --dry-run`; use `--all-missing` to include missing main repositories. Clean orphan endpoint caches without removing repository files.
- Keep linked-worktree memory uploads limited to directly attributed sessions and local artifacts, without expanding into main or sibling history. Existing main-checkout sync and local memory-search scope remain unchanged.

## 4.2.0 - 2026-12-25

- Opt into remote semantic context with `keel code search|status`, `keel index sync|watch`, and `keel mem search --semantic`. Use `--no-sync` for immediate cached-snapshot queries; remote requests default to a 60-second timeout.
- Merge environment, repository-local, user-default and non-secret shared configuration. Guard secrets and symbolic links; status reports configuration origins without credentials.
- Serve 17 MCP tools, including `keel_code_search` and `keel_code_status`. Shared hubs get four cancellable remote workers, an eight-root LRU watcher pool and per-repository sync locks while local requests remain responsive.
- Hydrate results from local files with blob-hash stale checks, active invariant IDs, Git hotspots and character budgets. Sync attributed, redacted memory incrementally and fall back to local memory search when remote retrieval is unavailable.

## 4.1.0 - 2026-12-18

- Use `keel-align` to clarify ambiguous requests before editing. The six bundled skills and managed guidance work without hooks.
- Track decisions under `## Open Questions` or `## 待决问题` in task specs. CLI and MCP show each question and flag unresolved ones on completion without blocking it.
- Opt into read-only reminders with `keel hook install`. Claude Code, Codex and Gemini CLI receive prompt context. Cursor receives session-start context. Configure `hooks.reminder`, `hooks.repoSignals` and `hooks.gitTimeoutMs` per project or locally.
- Keep other host settings intact during installation, migration and removal. Repository hook entries participate in `ablate` and `restore`. Unrelated JSONC and linked host settings produce doctor warnings while edits remain guarded.

## 4.0.0 - 2026-12-14

**Upgrading from 3.x:** `--lock-root` now defaults to project memory. MCP calls reject malformed selectors, and clients must match responses by JSON-RPC ID during verification. Unknown rule fields now fail matching. Check existing repositories with `keel doctor` and `keel rules check --strict`.

- Preview gate selection and report what ran, what was skipped, and what remains uncovered. Support required checks and direct producer-to-consumer contracts.
- Record optional task evidence, preserve Unicode and archived IDs, restore reopened tasks to the active list, and keep extension metadata.
- Match active rules only, validate lifecycle fields, protect the managed index, and prioritize constraints and repeated fixes for planned paths.
- Return search turn numbers and nearby context, improve session titles, and enforce configurable MCP memory ceilings.
- Reject malformed MCP selections without widening scope. Keep reads responsive during a running verification.

## 3.1.1 - 2026-12-08

- Resolve real CLI paths before repository discovery and revalidate cached MCP workspaces before each call, preserving HOME/ceiling and lock-root boundaries.
- Include both paths of renamed files when selecting rules and verification gates.
- Keep MCP verification cancellation responsive when other requests are queued.
- Match migration hook references to their actual repository paths, including Windows case differences, while preserving unrelated external hooks.
- Restore missing ancestors of empty snapshot directories within the existing restore transaction.
- Include the owning `root` in linked Keel/custom memory hits and sessions so their IDs can be read with `keel -C <root> mem show <id>` or MCP `root`.

## 3.1.0 - 2026-12-07

- Added read-only `keel context` / `keel_context`, opt-in rule bodies with `rules match --body`, and exact `rules show`.
- `task link` / `unlink` changes linked repositories without rewriting the task spec. MCP now exposes 15 tools.
- Added ignored `config.local.yaml` overrides for repo paths and jobs, and additional memory directories; ablate keeps the original local file. Gates accept `env` and `os` for portable execution.
- Remember sessions across sibling Git worktrees by default, with an opt-out. Attribution uses faster prefiltering, more command fields, and safe local path alias fallback.

## 3.0.0 - 2026-12-07

- Ctrl-C exits the MCP process after cleaning up active gates; cancelling a request still leaves subsequent requests usable.
- Memory snippets merge overlapping and adjacent highlights, report Unicode scalar offsets, and match phrases case-insensitively in mixed-language snippets.
- MCP tool results report repository information in the standard `_meta` object, not in custom top-level fields. JSON text payloads are unchanged.
- Added general repository selection: optional config links, repeatable `--repo`, and path inference; one-hop expansion, canonical deduplication, skipped partial checkouts, and lock-root enforcement.
- Linked any number of repositories to a single task contract, with cross-repository task lookup and task-driven verification. Rule matching groups absolute paths and evaluates each repository's Git changes independently.
- Added cross-workspace transcript ownership using structured metadata and tool inputs, and `--scope linked` for memory across selected repositories.
- **Breaking:** Machine output includes `root` and `rootFallback`; former top-level arrays are under `items`. Writes and verification now require a valid repository marker; ambiguous workspaces require an explicit root. Applying ablation requires a Git marker so removing `.keel/` does not leave a root that cannot be restored.
- MCP supports multi-workspace root refresh, memory adds mixed-language ranking and filters, and gates add bounded parallelism, cancellation, and timing.

## 2.1.0 - 2026-12-03

- Improved `keel mem search` relevance and live-session hygiene: equal project boost for `keel`/`custom` docs in `--scope all`, best-turn-per-session deduplication, command-echo filtering (including leading CLI options), `--exclude-session` / `excludeSession`, `--include-active` / `includeActive`, automatic active-session exclusion via environment variables, and explicit validation + MCP enum for `source`.
- Deduplicated leading `YYYY-MM-DD` date prefixes in `keel task create --slug` so today's date is prepended once and the full 48-character budget goes to the slug body.
- Added opt-in Claude Code repository guidance support (`keel init --claude`, automatic adoption of existing `CLAUDE.md`, `keel update` refresh, `keel doctor` marker checks, and transaction-safe `keel ablate` / `restore`).
- Added an ephemeral `distillHint` to `keel task done` / `keel_task_update(action: "done")` responses (highlighting up to three intersecting top-10 Git hotspots without writing to `meta.json`) and updated the managed guidance block to prompt distilling lessons into gates or rules.

## 2.0.1 - 2026-11-24

- Embedded `assets/keel.ico` (16–256px) and Windows PE version metadata into `keel.exe` via `build.rs` and `winresource`.
- Added copy-ready coding agent prompts for new-repo initialization, v2.x upgrades, and Trellis migration to the bilingual docs site.
- Made release tag validation and MCP `serverInfo.version` tests version-agnostic across patch releases.

## 2.0.0 - 2026-11-24

Pure Rust single-binary release (`keel`).

### Architecture & Packaging
- Consolidated the entire CLI and MCP server into a single pure-Rust binary (`keel`, ~3.6 MiB); removed the duplicate TypeScript core, standalone `keel-mcp` crate, and cross-runtime parity harness.
- Replaced `@pdxxxx/keel` on npm with a zero-dependency thin launcher (~10 KB packed) that downloads and SHA-256 verifies the matching GitHub Release binary on install.
- Updated CI and Release workflows for five native binary targets (`linux-x86_64`, `linux-aarch64`, `macos-arm64`, `macos-x86_64`, `windows-x86_64.exe`), uploading GitHub Release assets and `SHA256SUMS.txt` before publishing to npm via OIDC Trusted Publishing.

### New Commands & Reliability Fixes
- **`keel update`**: safely refreshes managed templates (`AGENTS.md` block, `.keel/rules/index.md`, `.agents/skills/keel-*`) without touching `.keel/config.yaml`, user rules, or tasks. `keel init --force` no longer overwrites user `config.yaml` unless `--reset-config` is passed.
- **`keel doctor`**: validates `.keel/config.yaml` strictly (catching typos, bad types, duplicate gate names), `AGENTS.md` marker integrity, `git` availability, and stale rules.
- **Global `-C, --root <PATH>` & `--json`**: supported consistently across CLI commands with clean single-line `stderr` error reporting.
- **Multi-repo MCP & 13 tools**: all 13 MCP tools (`keel_rules_*`, `keel_task_*`, `keel_verify`, `keel_hotspots`, `keel_mem_*`) accept highest-priority per-call `root`, support `initialize` `rootUri`/`workspaceFolders`, enforce homeless-directory write protection, and support `--lock-root`.
- **Verification safety**: added `timeoutMs` (default 120s, process-tree termination) and `maxOutputChars` (default 16,000, tail-preserving truncation) to `verify.gates`.
- **Memory & Git improvements**: added `--scope project | all` filtering and current-project score boosting, read-only `antigravity` and `gemini` transcript adapters, `keel_mem_show`, and nested monorepo git-path alignment.
- **Migration coverage**: expanded `keel migrate` to detect and safely clean Trellis leftovers in `.agents/skills/trellis-*`, `.codex/`, `.cursor/hooks*`, `.gemini/settings.json`, and `CLAUDE.md`.

## 1.1.0 - 2026-11-24

- Added incremental `verify.gates[].paths` + `keel verify --git / --staged / --base`, `keel rules check --stale / --strict`, `keel hotspots`, and `keel migrate scan / plan / cleanup / rollback`.

## 1.0.0 - 2026-11-24

- Initial release (`init`, `rules`, `task`, `verify`, `mem`, `ablate` / `restore`, `mcp`).

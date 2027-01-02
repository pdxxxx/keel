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
- **Breaking:** Machine output includes `root` and `rootFallback`; former top-level arrays are under `items`. Writes and verification now require a valid repository marker; ambiguous workspaces require an explicit root.
- MCP supports multi-workspace root refresh, memory adds mixed-language ranking and filters, and gates add bounded parallelism, cancellation, and timing.

## 2.1.0 — 2026-12-03

- **Live-session memory search**: equalized `--scope all` project boosting across `keel`, `custom`, and transcript sources; deduplicated results to the best turn per session; filtered search command echoes (including leading CLI options); added `--exclude-session` / `excludeSession`, `--include-active` / `includeActive`, and automatic active-session env exclusions; validated `source` with explicit errors and MCP enum metadata.
- **Task slug normalization**: stripped leading `YYYY-MM-DD` date prefixes in `keel task create --slug` before prepending today's date, preserving the full 48-character slug budget.
- **Claude Code entry file (`CLAUDE.md`)**: added `keel init --claude` and automatic adoption of existing `CLAUDE.md`, plus `keel update`, `keel doctor`, and SHA-256 snapshot `keel ablate` / `restore` support.
- **Distillation feedback loop**: added an ephemeral `distillHint` to `keel task done` / `keel_task_update(done)` responses (with up to three intersecting top-10 Git hotspots, never persisted to `meta.json`) and tightened the managed guidance block.

## 2.0.1 — 2026-11-24

- **Windows executable icon & metadata**: embedded `assets/keel.ico` (16–256px) and PE version metadata into `keel.exe` via `build.rs`.
- **Copy-ready agent prompts**: added onboarding and upgrade prompts to Getting Started and tightened the Trellis → Keel migration prompt.
- **Release tooling**: removed the hardcoded `2.0.0` version checks in `.github/check-release.mjs` and MCP handshake tests.

## 2.0.0 — 2026-11-24

Pure Rust single-binary release (`keel`).

- **Single pure-Rust binary**: consolidated the entire CLI and 13-tool stdio MCP server into one ~3.6 MiB executable; removed the duplicate TypeScript core, standalone `keel-mcp` crate, and dual-stack parity harness.
- **Zero-dependency npm distribution**: `@pdxxxx/keel` now ships a ~10 KB launcher that downloads and SHA-256 verifies the matching GitHub Release binary across 5 targets (`linux-x86_64`, `linux-aarch64`, `macos-arm64`, `macos-x86_64`, `windows-x86_64.exe`), published via OIDC Trusted Publishing after Release assets are live.
- **Safe upgrades & diagnostics**: added `keel update` (refreshes managed templates without touching `.keel/config.yaml`, rules, or tasks), `keel doctor` (strict config/marker/git/rules health check), global `-C/--root`, and clean single-line `stderr` diagnostics.
- **Multi-repo MCP & 13 tools**: added highest-priority per-call `root` across all 13 tools, `initialize` `rootUri`/`workspaceFolders`, homeless-directory write guard, `--lock-root`, plus `keel_rules_add`, `keel_task_update`, `keel_hotspots`, and `keel_mem_show`.
- **Verification safety**: added `timeoutMs` (process-tree termination on timeout) and `maxOutputChars` (tail-preserving truncation) to `verify.gates`.
- **Memory, Git & Migration**: added `--scope project | all` filtering and current-repo boosting, `antigravity` & `gemini` transcript adapters, nested monorepo git-path alignment, and multi-platform Trellis cleanup (`.agents/skills/trellis-*`, `.codex/`, `.cursor/hooks*`, `.gemini/settings.json`, `CLAUDE.md`).

## 1.1.0 — 2026-11-24

- Added incremental `verify.gates[].paths` + `keel verify --git / --staged / --base`, `keel rules check --stale / --strict`, `keel hotspots`, and `keel migrate scan / plan / cleanup / rollback`.

## 1.0.0 — 2026-11-24

- Initial release (`init`, `rules`, `task`, `verify`, `mem`, `ablate` / `restore`, `mcp`).

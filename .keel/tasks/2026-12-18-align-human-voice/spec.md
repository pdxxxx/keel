# Align intent, surface open questions and offer opt-in host reminders

## Goal

Help agents clarify intent and communicate evidence naturally. Make unresolved decisions visible across handoffs and offer optional, read-only reminders for four hosts.

## Non-Goals

- No orchestration policy, tool interception, automatic hook registration, new dependencies, release or changes to real host settings.

## Open Questions

- None. The supplied two-stage spec defines the scope and host wire formats.

## Acceptance Criteria

- [x] M1 ships six skills and managed guidance, exposes bilingual questions in CLI and MCP, and passes all gates before M2.
- [x] M2 covers reversible host configuration, fail-open emission, bounded Git signals, migration, diagnostics, ablation and restore. [gate:rust-tests]
- [x] The working tree passes strict linting. [gate:clippy]
- [x] The npm wrapper passes. [gate:npm-wrapper]
- [x] Repository health checks pass. [gate:doctor]
- [x] English and Chinese guides agree with the CLI. A second update reports no template drift.
- [x] Review fixes cover Cursor workspace roots, empty payloads, newest pending tasks and advisory doctor warnings without weakening write checks. [gate:rust-tests]
- [x] Verify the Codex prompt event name against the installed CLI and check the other native hosts in isolated projects.

## Decisions & Notes

- Keep questions in spec.md. Completion hints are advisory and never stored in meta.json.
- Install only on request. Use isolated temporary homes for host integration tests.
- A zero Git deadline disables only the Git signal. Cursor receives a session-start reminder. The other three hosts receive per-prompt context. No host settings are installed by init or update.
- Bound prompt size by counting questions without their text, shortening long IDs at Unicode boundaries and showing at most two tasks and five invariant IDs. The token budget is approximate.

## Handoff

M1 passed `keel verify --json` before M2. The four gates passed (rust-tests 10345 ms, clippy 4732 ms, npm-wrapper 878 ms, doctor 277 ms), coverage was complete and gaps and uncovered paths were empty. The rebuilt `keel update` refreshed AGENTS.md. A second preview found no creates or updates.

M2 passed `keel verify --task 2026-12-18-align-human-voice --record` on Windows with Rust 1.98. The run covered all configured gates and reported no gaps. All 143 Rust tests and 6 npm tests passed, Clippy accepted all targets with warnings denied, and doctor reported zero errors and warnings. The [recorded run](./keel-verification.json) includes each acceptance result. Both `keel update` and a second dry run returned empty created and updated lists.

Tests cover all four native payloads, dry runs, repeated installs, removal with shared settings, JSON diagnostics, junctions and a marked HOME. Migration preserved Keel registrations, ablation backed up exact bytes externally and restore rejected a conflicting edit before restoring the originals. Git tests cover skip paths, a missing executable, group timeout, invariant filtering and overflow. In a separate Windows check, Gemini emitted BeforeAgent and exited 0 after 110 ms with stdin held open.

`npm --prefix docs run build` passed. Both generated command pages include the hook anchor, BeforeAgent and openQuestionsHint. The optional repository-wide rustfmt check reports existing differences in 11 files. Comparing each formatting edit with HEAD found no new differences.

The initial pass used CLI fixtures only. The native host checks below followed separately. The installed Keel on PATH is unchanged. Rust 1.89 and non-Windows hosts were not run here.

### Review follow-up

Regression tests reproduced all four findings before the fixes. A Cursor subprocess started outside the repository without `-C` now reads project and local settings from the first nonempty workspace root, with a nonempty `cwd` taking priority. All four hosts receive `{}` when no text remains. Three pending tasks with missing timestamps produced the newest two IDs and `+1 more`. Closed and resolved tasks were excluded.

Doctor warns on unrelated JSONC or linked settings. Damaged JSON containing either Keel marker and a valid JSON entry for the wrong host still fail. Install, uninstall and ablate rejected invalid JSON and Windows junctions without changing the fixtures.

The rebuilt binary reported zero changes for `update --dry-run`. The review run passed all seven criteria at that point with complete gate coverage, no gaps and no uncovered paths. All 147 Rust tests and 6 npm tests passed. Strict Clippy passed and doctor returned no errors or warnings. The English and Chinese command pages built and were checked for the updated behavior.

### Native host checks

The original Codex response omitted `hookEventName`. Codex CLI 0.179.0 executed Keel and completed the turn but dropped the reminder from the model request in both scopes. A control using the event-tagged Claude payload delivered it. With approval, the Codex response now includes `UserPromptSubmit` as shown in the [Codex hooks reference](https://developers.openai.com/codex/hooks/). The CLI regression test failed on the old payload and passed after the fix.

All 16 combinations passed on Windows across Claude Code 2.1.352, Codex 0.179.0, Gemini CLI 0.74.1 and Cursor Agent 2026.12.15-99da7c2. Each CLI ran with repository and global registration and both settings enabled or disabled. Enabled requests carried the reminder, an unpredictable task ID with count 2 and the matching invariant ID. Disabled requests omitted all three. No raw question text appeared. Cursor sent 503 bytes of hook context when enabled and zero when disabled. Codex 0.165.0-alpha.1.2 also delivered both enabled cases.

The tests used temporary profiles and worktrees with local test services. Codex skipped the untrusted control. The automated runs verified the only registered command, source and executable before allowing that invocation in the isolated profile. A normal Codex user must review the hook in `/hooks`. These checks establish CLI delivery to the local endpoint. Live model behavior, account access and desktop UI sessions were outside the run. See [host observations](./host-checks.json) and the [latest gate results](./keel-verification.json).

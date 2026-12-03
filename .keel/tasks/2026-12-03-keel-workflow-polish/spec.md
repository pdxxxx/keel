# Improve memory search, task IDs, Claude entry and distillation hints

## Goal

- Make memory search useful during a live session and make the next step after task completion visible.
- Normalize dated task slugs and support Claude Code's repository entry file alongside `AGENTS.md`.

## Non-Goals

- No vendor hooks, orchestration, or built-in LLM calls; no changes to task metadata or snapshot formats.

## Acceptance Criteria

- [x] Search boosts all project matches equally, filters active sessions and command echoes, returns one hit per session, and reports unknown sources on CLI and MCP.
- [x] Task IDs use today's date once, reserve 48 characters for the slug body, and retain atomic collision handling.
- [x] `CLAUDE.md` is opt-in for new files; refresh and doctor validate managed markers, and ablation/restore use the existing snapshot transaction. Trellis cleanup preserves Keel blocks.
- [x] Only `task done` returns a gate/rule hint, optionally with relevant Git hotspots; no hint is written to disk.
- [x] CLI and stdio tests cover the new contracts, documentation matches, and all four `keel verify` gates pass.

## Decisions & Notes

- `--include-active` / `includeActive` only disables environment-based exclusions. `mem show` still returns the underlying transcript turns.
- Search echo detection skips leading CLI options before matching the query, without treating ordinary tool discussion as an echo.
- Intersect the top 10 hotspots with uncommitted changes; if none intersect, check the latest commit. Show at most three paths.
- Init and update reject linked `CLAUDE.md` paths before reading the file or making changes.

## Verification

- `cargo run --locked --quiet -- verify --json`: all four gates passed after the review fixes. 62 Rust tests (29 unit, 20 CLI, 13 stdio) and 6 npm wrapper tests passed; Clippy exited 0 with `-D warnings`; doctor reported no errors or warnings.
- Run Windows tests with `TEMP` and `TMP` outside any ancestor containing `.keel/` or `.git/`. The default temp directory here is below a user-level `.keel/`, which changes what the root-discovery fixtures see.

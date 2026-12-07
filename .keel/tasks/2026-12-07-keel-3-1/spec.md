# Keel v3.1.0 workflow refinements

## Goal

Improve local memory attribution and streamline everyday repository work while keeping Keel portable, read-only where advertised, and compatible with tracked v3.0.0 config.

## Non-Goals

- No new external service, editor orchestration, SQLite/C dependency, or new scan of personal data for acceptance.
- Public publication and PATH installation are separate from local development and validation.

## Acceptance Criteria

- [x] Directory-name prefilter and bounded local alias fallback preserve late, multi-root transcript attribution; command spelling and search echoes are handled.
- [x] Project and linked memory recognize real Git sibling worktrees without duplicating their checked-in rules/tasks; opt-out and locked roots are enforced.
- [x] Rule bodies are opt-in for ordinary matches and available by exact ID; CLI and MCP agree.
- [x] Strict local config can map repo paths, override jobs and add memory sources; it never makes a root or enters ablation snapshots. Doctor warns about unignored local config.
- [x] Validation gates support string environment variables and platform skips in single and linked runs.
- [x] Link/unlink preserves spec bytes; context aggregates tasks, changes, rules, sessions and hotspots with no writes and safe unmarked fallback.
- [x] 15-tool MCP schema, managed guidance, bilingual docs and v3.1.0 manifests/changelogs are updated.
- [x] Windows full gates, strict rules, local release check, and equivalent synthetic performance comparison are recorded. Any untested platform or private corpus is identified.

## Decisions & Notes

- Follow the repository root and ablation invariants and preserve one task spec. Test only with isolated homes and synthetic repositories/transcripts.
- See [Windows validation](research/windows-validation.md) for actual test totals, synthetic timing, and the platform/real-corpus limits.

# Trustworthy verification, project knowledge and cross-repository handoff

## Goal

An agent should know which constraints apply now, what actually ran and what
still needs acceptance. Ship the review as one local, tested CLI/MCP change.

## Non-Goals

No release or changes to installed clients. Keep one Rust binary and one spec.
No agent orchestration, private histories in tests, automatic policy deletion,
model API, Git hooks, or mandatory workflow for casual edits.

## Acceptance Criteria

- [x] Fix metadata loss, ID reuse, reopen visibility, rule scope and template collisions. [gate:rust-tests]
- [x] Reject malformed MCP selections and enforce a service memory ceiling on search, list and show. [gate:rust-tests]
- [x] Share a side-effect-free plan with real runs. Report selection, checkout, uncovered paths, skip causes and required gaps independently of success. [gate:rust-tests]
- [x] Trigger named checks in unchanged consumers from the primary checkout, respecting lock boundaries and one-hop selection. [gate:rust-tests]
- [x] Support explicit task evidence, manual acceptance, progress and handoff without rewriting a user's spec. [gate:rust-tests]
- [x] Distinguish active constraints from historical records; diagnose retired decisions, bad links, stale gates and low-signal rules. [gate:rust-tests]
- [x] Open search results at their matching turn; prioritize relevant context, recurring fixes and planned paths before any edit. [gate:rust-tests]
- [x] Keep MCP reads responsive during verification while serializing conflicting operations and preserving cancellation. [gate:rust-tests]
- [x] Check all Rust targets for warnings. [gate:clippy]
- [x] Pass the launcher tests. [gate:npm-wrapper]
- [x] Check project configuration and templates. [gate:doctor]
- [x] Build Windows release and bilingual documentation, exercise [isolated ablation comparisons](research/evaluation.md) and inspect the rendered command, contract and MCP sections.

## Decisions & Notes

- Baseline: 33576ab, 3.1.1. Work in order: input boundaries and storage;
  plan, execution and evidence; retrieval and handoff; integration and evaluation.
- Keep passed for executed checks plus explicitly required obligations. Staged
  selection continues to execute against the working tree; expose that distinction.
- Use declared one-hop relationships rather than inferring a build graph.
- Validate in disposable repositories with synthetic transcripts. The November
  graph predates the current source; use direct source and live CLI/stdio checks.
- The release binary returns the active root-discovery-boundary rule first for
  `mem search "MCP root" --source keel --scope project --intent current`.
  `context --paths src/mcp_root.rs` ranks the planned file first even with
  other changes in the checkout. Strict rule checking passed with zero warnings.

## Verification

- [Recorded run](keel-verification.json): all four gates passed on Windows;
  126 Rust tests (61 unit, 32 CLI, 3 local config, 4 migration, 4 root
  boundary and 22 stdio), 6 npm tests, strict Clippy, and doctor with no
  warnings. The gate references were evaluated before marking the boxes.
- The CLI regression passes with the current producer input, fails when that
  input becomes incompatible, and reports missing required consumers. The
  MCP regression reads another repository while verification runs, cancels
  the running request, and successfully runs the next verification.
- Local executable: `target/release/keel.exe`. Built the English and Chinese
  VitePress guides; the managed update preview reported no pending changes.

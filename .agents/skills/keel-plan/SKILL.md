---
name: keel-plan
description: Align requirements and persist a concise living task spec in .keel/tasks/ when work is multi-step, ambiguous, or spans sessions.
---

# Keel Plan

Use this skill when a request is ambiguous, multi-step, or likely to span sessions. Skip it for trivial edits.

1. Start with `keel context` to collect open tasks, changes, full matched rules, and recent related sessions. Then explore the relevant code.
2. Use `keel rules match --body <target-paths>` or `keel rules show <id>` for exact constraints; check prior decisions with `keel mem search "<topic>"`.
3. Anchor work in the target repo with CLI `-C <target-repo>` or MCP `root`. For multiple repositories, declare optional `.keel/config.yaml` `repos` (repeatable aliases) or run `keel task create "<title>" --repo <name|path> ...`; keep the spec in the primary repo. Use `keel task link` / `unlink` to adjust the repo list without rewriting the spec.
4. Maintain a single concise `spec.md` covering **Goal**, **Non-Goals**, **Acceptance Criteria**, and key **Decisions**. Put deeper technical notes in `research/` if needed.
5. Execution strategy (inline vs. native sub-agents/swarms) is up to the host harness once requirements are clear.

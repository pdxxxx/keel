---
name: keel-plan
description: Save a shared task contract in .keel/tasks/ for work spanning steps, repositories or sessions.
---

# Keel Plan

Use `keel-align` to clarify intent and `keel-plan` to preserve the agreement. Skip the spec for a simple one-turn change.

1. If the goal, boundaries or approach are unclear, start with `keel-align`. At minimum, check the facts first and ask only about unresolved choices, each with a recommendation. Use `keel context --task <id>` to resume a handoff or `keel context --paths <files...>` to see constraints and checks before a diff exists.
2. Use `keel rules match --body <target-paths>` or `keel rules show <id>` for exact constraints; check prior decisions with `keel mem search "<topic>"`.
3. Anchor work in the target repo with CLI `-C <target-repo>` or MCP `root`. For multiple repositories, declare optional `.keel/config.yaml` `repos` (repeatable aliases) or run `keel task create "<title>" --repo <name|path> ...`; keep the spec in the primary repo. Use `keel task link` / `unlink` to adjust the repo list without rewriting the spec.
4. Keep one `spec.md` with **Goal**, **Non-Goals**, **Open Questions**, **Acceptance Criteria**, **Decisions & Notes** and **Handoff**. Record deferred decisions under `## Open Questions` as `- [ ] ...` instead of guessing. Check them off or move settled answers to Decisions & Notes. An acceptance item can end with `[gate:sdk:contract]` to identify executable evidence.
5. Leave the next action and any blocker in Handoff. The host decides how to schedule the work.

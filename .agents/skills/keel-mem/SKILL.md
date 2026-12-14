---
name: keel-mem
description: Recall past decisions, debugging trails, and rationale across local AI coding sessions and repository specs using keel mem.
---

# Keel Mem

Use this whenever someone asks "why did we do X?", "how did we fix this before?", or before refactoring unfamiliar code.

1. Anchor local memory with CLI `-C <target-repo>` or MCP `root`. Run `keel mem search "<keywords>" --scope project` for one project, or `--scope linked` (optionally repeating `--repo <name|path>`) for the selected repositories' transcripts and task/rule artifacts. Sibling Git worktree transcripts are included by default; use `--no-worktrees` for this checkout only.
2. For present constraints use `--intent current` and check matching active rules. For historical reasoning keep the default relevance order. Follow `supersededBy` rather than reapplying an old decision.
3. Open the hit with `keel mem show <session-id> --around <turn>`. Use the result's root for linked artifacts. Confirm the current source before distilling rationale into `.keel/rules/`.

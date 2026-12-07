---
name: keel-mem
description: Recall past decisions, debugging trails, and rationale across local AI coding sessions and repository specs using keel mem.
---

# Keel Mem

Use this whenever someone asks "why did we do X?", "how did we fix this before?", or before refactoring unfamiliar code.

1. Anchor local memory with CLI `-C <target-repo>` or MCP `root`. Run `keel mem search "<keywords>" --scope project` for one project, or `--scope linked` (optionally repeating `--repo <name|path>`) for the selected repositories' transcripts and task/rule artifacts. Sibling Git worktree transcripts are included by default; use `--no-worktrees` for this checkout only.
2. Inspect full context for a relevant session with `keel mem show <session-id>`.
3. Quote concrete rationale rather than guessing; if the decision matters long-term, distill it into `.keel/rules/`.

---
name: keel-distill
description: Distill non-obvious engineering lessons, bug root causes, or architectural decisions into executable gates or concise .keel/rules/ entries.
---

# Keel Distill

Use this after solving a tricky bug, finishing an architectural change, or resolving a recurring review comment.

1. Ask first: **Can this be enforced deterministically** (a unit test, invariant test, lint rule, or schema check)? If yes, write the check and ensure it runs under `keel verify`.
2. Otherwise, if the insight cannot be inferred just from reading the code, add or update a concise scoped rule via `keel rules add <id> --summary "..." --paths "..."` and explain **Why**.
3. Put each rule in the repository that owns the invariant. Use CLI `-C <target-repo>` or MCP `root`; review linked diffs with `keel rules match --git --linked` or repeated `--repo`.
4. Give the rule a concrete reason with `--body`. For an obsolete decision, set `status: superseded` and `supersededBy: <active-id>`. Use `verifiedBy` for existing gates, then run `keel rules check --strict`. Inspect recurring fixes in context before inferring a regression.

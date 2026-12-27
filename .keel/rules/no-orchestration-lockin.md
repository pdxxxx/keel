---
id: no-orchestration-lockin
summary: No tool orchestration or interception except opt-in fail-open shell input rewriting
severity: invariant
paths:
  - src/**
---

# Zero Orchestration Lock-In

## Why

Modern AI coding harnesses evolve native sub-agent, swarm, and worktree scheduling rapidly. Hard-coding sub-agent roles or intercepting vendor-specific `PreToolUse` hooks creates control-plane conflict and brittle maintenance debt. Keel stays strictly in the repository contract, memory, and deterministic verification layer.

Only an explicit `keel hook install` may register a reminder. Never install hooks from `init` or `update`. Prompt or session reminders may add read-only context and must always fail open (exit 0). Never block a turn, orchestrate tool calls or prescribe a sub-agent topology.

The sole exception to no interception is `keel hook install --host <supported-host> --compact`, independent of reminders. Only a shell-specific `PreToolUse` handler may propose a validated simple argv rewrite to `keel run --compact -- …`. It must be read-only, offline and fail open (exit 0, no change on uncertainty), never execute the command or intercept tools generally. Keep normal host permission checks. Only explicitly installed Codex Compact may emit the required `PreToolUse` `permissionDecision: "allow"` together with an exact allowlisted `updatedInput`. Never emit a standalone allow, answer `PermissionRequest`, change trust or alter approval policy.

---
id: no-orchestration-lockin
summary: Never enforce sub-agent topologies or vendor hook interception in core
severity: invariant
paths:
  - src/**
---

# Zero Orchestration Lock-In

## Why

Modern AI coding harnesses evolve native sub-agent, swarm, and worktree scheduling rapidly. Hard-coding sub-agent roles or intercepting vendor-specific `PreToolUse` hooks creates control-plane conflict and brittle maintenance debt. Keel stays strictly in the repository contract, memory, and deterministic verification layer.

Only an explicit `keel hook install` may register a reminder. Never install one from `init` or `update`. Prompt or session reminders may add read-only context and must always fail open (exit 0). Never intercept tool calls, block a turn or prescribe a sub-agent topology.

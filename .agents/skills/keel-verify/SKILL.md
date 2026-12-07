---
name: keel-verify
description: Verify changes against deterministic project gates, matched Keel invariants, and task acceptance criteria before finishing.
---

# Keel Verify

Run this before declaring work complete:

1. Anchor validation in the target repo with CLI `-C <target-repo>` or MCP `root`. Run `keel verify` for one repo; for a shared contract use `keel verify --task <id>`, or select repositories with `--linked` and repeatable `--repo <name|path>`.
2. Run `keel rules match --git --body` and confirm the diff respects every matched invariant. Use gate `env` and `os` for portable validation; put machine-specific jobs in ignored `.keel/config.local.yaml`.
3. If working on an active task under `.keel/tasks/`, verify every acceptance criterion in `spec.md`.
4. For high-risk or cross-module changes, prefer a fresh-context review of the diff to catch blind spots.

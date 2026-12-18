---
name: keel-verify
description: Verify changes against deterministic project gates, matched Keel invariants, and task acceptance criteria before finishing.
---

# Keel Verify

Run this before declaring work complete:

1. Choose CLI `-C <target-repo>` or MCP `root`. Use `keel verify` for a single checkout; use `keel verify --task <id>`, `--linked` or repeated `--repo` for shared work. Preview with `--plan` when selection is unclear. A plan is not a run. `--staged` selects paths but executes against the working tree.
2. Review `executed`, `coverage`, `gaps`, `uncovered` and each repository's skips before claiming success. For a contract, confirm the consumer read the current producer input from `KEEL_CONTRACT_ROOT`.
3. Check the diff against `keel rules match --git --body` and every acceptance item in `spec.md`. When keeping evidence, use `keel verify --task <id> --record` for the actual run. Keep manual observations in the spec. Report remaining gaps even when `passed` is true.
4. For high-risk or cross-module changes, prefer a fresh-context review of the diff to catch blind spots.
5. Lead with the result in the user's language. Say which checks actually ran, what they showed, which paths went untested and what risk remains. Skip fixed report templates and raw JSON recitals.

---
id: "root-discovery-boundary"
summary: "Require a real repository marker and fence implicit root discovery"
severity: invariant
verifiedBy: [rust-tests]
paths:
  - "src/paths.rs"
  - "src/mcp_root.rs"
  - "src/cli.rs"
  - "src/hook.rs"
---

A directory named `.keel/` is not by itself a repository marker. Require a real `.keel/config.yaml` to recognize the Keel root; otherwise continue within the boundary to a legitimate Git marker. Never use HOME, a filesystem root, or a path above a `KEEL_CEILING_DIRS` entry as an implicit root.

An unmarked directory can be read only as a reported fallback. Mutating commands and verification must report a missing repository marker instead of writing there; explicit selection resolves ambiguity, not missing authorization. `init` is the sole command that creates a new root marker. Keep this invariant on both the CLI and MCP entry points and test it with an isolated HOME containing a stray `.keel/`.

Repository hook edits follow the same boundary. Only explicit `--global` hook operations may edit host settings in HOME. Treat those registrations as global even when HOME is itself a marked dotfiles repository.

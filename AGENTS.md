<!-- KEEL:START -->
# Keel Engineering Context

Start an unfamiliar session with `keel context`. Before non-trivial edits, use `keel rules match --body <paths...>` or `keel rules show <id>` for the full constraints. Record multi-step contracts with `keel task create` and retrieve past decisions with `keel mem search`.
If your session is in a different workspace, target the repository with `keel -C <target-repo>` or pass the MCP `root` parameter (`root: "<target-repo>"`). For work across any number of repositories, use `.keel/config.yaml` `repos` or repeat `--repo`; use `--linked`, `--scope linked`, or `keel verify --task <id>` as appropriate. Keep one task spec.
Run `keel verify` before finishing. Check coverage and gaps separately from pass/fail; `--staged` selects paths, not an isolated snapshot. After fixing a non-obvious cause, prefer a verification gate; otherwise record a scoped rule with `keel rules add`. Keel does not prescribe how your agent schedules work.
<!-- KEEL:END -->

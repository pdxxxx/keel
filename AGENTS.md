<!-- KEEL:START -->
# Keel Engineering Context

Use `keel rules match <paths...>` before non-trivial edits. Record multi-step contracts with `keel task create` and retrieve past decisions with `keel mem search`.
When calling `keel_*` MCP tools, pass the target repository path as `root` whenever known.
Run `keel verify` before finishing. After fixing a non-obvious cause, prefer a verification gate; otherwise record a scoped rule with `keel rules add`. Keel does not prescribe how your agent schedules work.
<!-- KEEL:END -->

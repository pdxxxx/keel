# Fix eight review findings and release Keel 3.1.1

## Goal

- Repair all eight confirmed full-repository review findings and publish Keel 3.1.1 through the existing GitHub tag/release/npm workflow.

## Non-Goals

- Preserve the existing `--base` selection contract and unrelated behavior. No new orchestration layer or repository-wide refactor.

## Acceptance Criteria

- [x] CLI root discovery respects real paths, junctions and HOME/ceiling boundaries.
- [x] MCP revalidates cached workspace paths and markers on every call, including lock enforcement.
- [x] Git change selection includes both sides of renames for all applicable modes.
- [x] Queued MCP requests cannot prevent cancellation of a running verification.
- [x] Migration preserves hooks outside the repository and recognizes Windows path case correctly.
- [x] Restore creates missing ancestors of empty snapshot directories transactionally.
- [x] Linked memory hits and sessions can be opened through the existing CLI/MCP show entry points.
- [x] Targeted regressions, `keel verify`, release version checks and release build pass.
- [x] Push the committed version and v3.1.1 tag; verify release assets, npm publication and installed-package smoke test.

## Decisions & Notes

- Starting commit: a8d1e7bec9b15f71ab5c569511ab7f55b7900f52 (origin/main and v3.1.0). Remote and npm both report 3.1.0.
- Ownership: root boundary investigator owns paths/mcp_root and tests/root_boundaries.rs; snapshot investigator owns migrate/snapshot and tests/migration_restore.rs; main agent owns Git selection, MCP cancellation, memory round-trip, documentation and publication.
- Graph generation 2026-11-24 is stale; all affected code is checked directly against current source. Regression tests become lasting gates in the existing cargo test gate.
- Linked Keel/custom results carry their configuration owner's root. Existing `-C` and MCP `root` read those results without adding selection flags to `mem show`; CLI/MCP regressions cover temporary peers and external custom directories.
- Local acceptance: 118 Rust tests, 6 npm tests, Clippy, doctor, release build, package version check, npm package inventory and VitePress build passed.

## Release acceptance

- Release commit: `facc5de334423bfba52ad0bae2a7ffc5aa62c986`, pushed to `main` and tagged `v3.1.1`.
- [CI](https://github.com/pdxxxx/keel/actions/runs/48002198275) passed on Windows, macOS and Linux, including Unix-only path regressions. [Documentation deployment](https://github.com/pdxxxx/keel/actions/runs/48002198257) succeeded.
- [Release workflow](https://github.com/pdxxxx/keel/actions/runs/48002735050) passed all five binary builds, GitHub publication and npm publication.
- [GitHub Release](https://github.com/pdxxxx/keel/releases/tag/v3.1.1) contains Windows x64, macOS arm64/x64 and Linux arm64/x64 binaries plus `SHA256SUMS.txt`.
- npm reports `@pdxxxx/keel@3.1.1` and `latest: 3.1.1`. A fresh installation from the public registry ran the package's checksum-verifying postinstall and passed `--version`, `init`, `doctor`, `context`, MCP initialization and the 15-tool catalog smoke test.

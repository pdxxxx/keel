# Release Keel 4.0.0 and upgrade the Windows installation

## Goal

Publish the [engineering evidence changes](../2026-12-14-engineering-evidence/spec.md) as Keel 4.0.0. Upgrade the existing Windows Cargo installation and give other machines a tested upgrade path.

## Non-Goals

Keep the existing GitHub Actions, npm trusted publishing and Pages workflows. No migration of unrelated checkouts.

## Acceptance Criteria

- [x] Align Cargo, npm, lockfile and bilingual release/upgrade guidance.
- [x] Validate the release build, package inventory, project gates and documentation.
- [x] Publish main and an annotated v4.0.0 tag; confirm CI, Pages, five native assets and the checksum manifest.
- [x] Verify the registry version and an isolated npm install with the published asset.
- [x] Upgrade the active Cargo installation and smoke-test CLI, project templates and MCP.

## Decisions & Notes

- Starting main: 33576ab. GitHub, npm and the active installation reported 3.1.1.
- [Release commit 5dbfa6c](https://github.com/pdxxxx/keel/commit/5dbfa6cfb7c6e13e377e7e3cdd0e53dbde869e3d) passed [CI on macOS, Windows and Linux](https://github.com/pdxxxx/keel/actions/runs/49208997853) before tagging. The public annotated tag points to the same commit.
- An isolated Cargo install from the public v4.0.0 tag passed CLI and MCP version, catalog, scope and preview checks.
- The [Release workflow](https://github.com/pdxxxx/keel/actions/runs/49209514533) passed all seven jobs. [Keel v4.0.0](https://github.com/pdxxxx/keel/releases/tag/v4.0.0) is the public stable release with five native binaries and SHA256SUMS.txt. The manifest names all five targets. The release notes include installer commands and migration guidance.
- [npm 4.0.0](https://www.npmjs.com/package/@pdxxxx/keel/v/4.0.0) is tagged latest and has the same gitHead as the release. Registry metadata and tarball became available at different times. After the tarball returned HTTP 200, the pinned global npm command upgraded an isolated 3.1.1 prefix. The checksum-verifying postinstall, CLI 4.0.0, MCP 4.0.0 with 15 tools, project scope, verification preview and doctor all passed.
- Major release for changed memory defaults under lock, strict argument and rule validation, and concurrent MCP replies.
- Local release preflight: matching tag and manifests, eight npm package files, Windows release product version 4.0.0, 126 Rust and 6 launcher tests, strict Clippy, doctor and rule checks. Both VitePress upgrade pages rendered the pinned npm and Cargo commands.
- [Pages](https://github.com/pdxxxx/keel/actions/runs/49208997845) deployed. Both [Chinese](https://pdxxxx.github.io/keel/zh/guide/getting-started#upgrade) and [English](https://pdxxxx.github.io/keel/guide/getting-started#upgrade) returned HTTP 200 and included the upgrade anchor, commands and agent prompt.
- Installed the release commit over the existing Windows Cargo 3.1.1 installation. A fresh shell and stdio initialize reported 4.0.0; all 15 tools were advertised, lock-root defaulted to project memory, and preview executed zero commands. A 3.1.1 fixture upgraded six managed files; a second preview had no changes. User rules, project configuration, task metadata and spec were byte-identical.

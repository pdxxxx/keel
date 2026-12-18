# Publish Keel 4.1.0 to GitHub and npm

## Goal

Publish the [alignment and host reminder changes](../2026-12-18-align-human-voice/spec.md) as Keel 4.1.0 on GitHub and npm. Upgrade the existing Windows Cargo installation and refresh this repository as requested during release.

## Non-Goals

Keep the existing distribution channels. Leave host settings, running sessions and unrelated projects alone.

## Open Questions

- None.

## Acceptance Criteria

- [x] Verify version consistency, package contents, project gates, docs and a Windows release build.
- [x] Push main, pass CI and publish an annotated v4.1.0 tag on the tested commit.
- [x] Confirm all five native assets, the SHA-256 manifest and the published npm package.
- [x] Run an isolated public npm install and check CLI, MCP, template upgrades and hook output.
- [x] Upgrade the existing Windows Cargo installation and verify the active CLI, MCP and project templates.

## Decisions & Notes

- Both registries started at 4.0.0. The previous tag points to 5dbfa6c. Local and remote main both started at a500b06.
- Use a minor version for additive commands and optional task fields. The release workflow uploads binaries before trusted publishing to npm.
- Local checks passed with 147 Rust tests, 6 npm tests, strict Clippy, doctor and strict rule checks. The tag, manifests, Windows file version and CLI all matched 4.1.0. The npm dry run listed eight files and the Cargo package listed all six skills. The template preview was empty.
- [Commit fd5721f](https://github.com/pdxxxx/keel/commit/fd5721ff0da431d12b0f99912ee251ad4b8e07e5) passed [Linux, macOS and Windows CI](https://github.com/pdxxxx/keel/actions/runs/50242817754). Both remote main and the peeled annotated tag pointed at that commit when the release started.
- [Pages deployed](https://github.com/pdxxxx/keel/actions/runs/50242817756). The live English and Chinese upgrade pages included both pinned installers. Both command pages included the hook anchor, Cursor workspace roots and Codex event name.
- Installed public 4.0.0 in an isolated npm prefix and saved hashes for a project configuration, user rule, task metadata and spec before upgrading.
- All seven [release jobs](https://github.com/pdxxxx/keel/actions/runs/50243388613) passed. [Keel v4.1.0](https://github.com/pdxxxx/keel/releases/tag/v4.1.0) is public with English and Chinese notes. All five public binaries matched [SHA256SUMS.txt](https://github.com/pdxxxx/keel/releases/download/v4.1.0/SHA256SUMS.txt). The manifest digest matched the GitHub asset metadata.
- [npm 4.1.0](https://www.npmjs.com/package/@pdxxxx/keel/v/4.1.0) is tagged `latest`. The registry reports the release commit as `gitHead` and lists provenance. After transient 404s the public tarball matched its SHA-512 integrity value and contained eight files.
- After a transient download failure the pinned npm upgrade ran the checksum-verifying postinstall. The installed Windows executable matched the GitHub binary (SHA-256 `40ca9948b2461f52b71223f15b2d0a623c806476591fae4bc4e28b1c4589cf8f`). npm 11.16.0 warned that the install script had no explicit allowScripts entry, but it executed successfully.
- The isolated project gained `keel-align` and refreshed its two guidance files and five existing skills. All four original hashes stayed unchanged. Doctor was clean, a second template preview was empty, no hooks were installed and four output schemas passed. MCP reported 4.1.0, listed 15 tools and returned the same task questions as the CLI.
- The existing Cargo path installation was replaced with a locked build from the exact tag checkout. Cargo warned that the locked versions of `pin-project-lite` 0.2.18 and `serde`, `serde_core` and `serde_derive` 1.0.229 were yanked. The install succeeded with the release lockfile intact.
- Fresh local CLI and MCP processes reported 4.1.0. MCP listed 15 tools and read the completed feature task. The installed `keel update` and its dry run both reported zero creates or updates in this checkout. Doctor and strict rule checks were clean.

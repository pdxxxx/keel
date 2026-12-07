# Windows validation

- Scope: release source based on `d4eacbc`, Windows CodingMiao runner, isolated HOME, temporary Git repositories/worktrees/junctions and transcripts only. No private transcript or host configuration was read or changed.
- `keel verify` passed all four gates: 61 Rust unit tests, 24 CLI tests, 3 local configuration integration tests, and 19 stdio tests (107 total); strict Clippy, npm wrapper and doctor passed. `cargo run -- rules check --strict` passed 3/3 rules; `TAG=v3.1.0 node .github/check-release.mjs` passed. Full local output: `target/keel-v3.1.0-verify.windows.json`.
- CLI exercises actual default context with Git changes, rule bodies, open tasks, a related synthetic transcript, and a hotspot. Stdio exercises 15 schemas, context, link/unlink, regular and locked worktree memory, and safe unmarked fallback. The local configuration fixture is preserved byte-for-byte through ablation and restoration.
- Synthetic benchmark: same Windows host, separately built release binaries, 220 files / 22,000 turns; Codex scenarios also contain 22,000 unrelated tool-call records. Numbers are medians of seven warm measurements.

| Scenario | v3.0.0 | v3.1.0 | Hits |
| --- | ---: | ---: | ---: |
| Custom, all | 16.49 ms | 16.35 ms | 15 → 15 |
| Codex, all | 28.55 ms | 19.28 ms | 15 → 15 |
| Codex, project | 25.24 ms | 15.61 ms | 15 → 15 |

- A real Windows junction validated the local alias fallback. The test volume did not create NTFS 8.3 aliases; native 8.3 behavior remains unverified here. The real private-corpus 0.12 s target and Linux/macOS have not been measured or run. No publish or PATH change was attempted.

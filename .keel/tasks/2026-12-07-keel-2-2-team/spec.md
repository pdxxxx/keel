# Keel: multi-workspace roots, memory ranking, parallel gates

- [x] Write only with a real marker except init; protect HOME and discovery ceiling, resolve all declared workspace roots, reject ambiguous writes/cross-project paths, report effective root, refresh roots-capable MCP clients.
- [x] Mixed-language memory with token boundaries, identifier splitting, CJK bigrams, quoted phrases, BM25-style deterministic ranking, cleaned snippets, and date/role/per-session filters.
- [x] Bounded gate jobs, serial/group exclusion, fail-fast and cancellation of only owned trees, timings and config-order output.
- [x] Verify Windows CLI/stdio, strict Clippy, npm wrapper and doctor using isolated HOME and synthetic data.

## Scope and decisions

Use the independent local worktree. No network calls/persistent memory index, agent/vendor hooks, external publication, real history, or edits in the actual user HOME. Split absolute paths from different workspaces into separate calls. Keep old config valid, but bump to 3.0.0 because arrays now need an items envelope for root metadata and write fallback is removed.

## Verification evidence

- Windows `keel verify`: all four gates passed (39 unit + 22 CLI + 15 stdio, strict Clippy, npm wrapper, doctor). Full gate output: [keel-verify-windows-final.json](research/keel-verify-windows-final.json).
- A real stdio cancellation stopped exactly the active synthetic gate trees, left queued and unrelated synthetic work alone, and the same server continued to answer requests. Unix execution was not tested in this Windows runner.
- Synthetic memory benchmark: 220 files, 22,000 turns, release binaries, seven warm iterations; old 16.93 ms, new 17.25 ms median. Run `pwsh -File tests/bench_mem_synthetic.ps1` to repeat. This is not proof of no slowdown or of the real-corpus 0.32 s target; private transcripts were not accessed.
- Three one-second synthetic gates: 5,154 ms serial vs 1,913 ms with three jobs (including Windows subprocess launch overhead).

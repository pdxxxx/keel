# Getting Started

## Install

Install via npm (downloads and SHA-256 verifies the prebuilt native Rust binary for your platform):

```sh
npm install -g @pdxxxx/keel@latest
```

Or build from source with Rust 1.89+:

```sh
cargo install --git https://github.com/pdxxxx/keel --locked
```

[GitHub Releases](https://github.com/pdxxxx/keel/releases) provides binaries for Linux (`x86_64`, `aarch64`), macOS (Apple Silicon and Intel), and Windows x64.

Verify:

```sh
keel --version
```

## Initialize a repository

```sh
keel init
```

This creates:

```text
.keel/
  config.yaml        # detected verify gates (typecheck, lint, test) & memory sources
  rules/
    index.md         # rule format reference
  tasks/             # optional single-file task specs
AGENTS.md            # managed block (<!-- KEEL:START --> ... <!-- KEEL:END -->)
.agents/skills/      # keel-align, keel-plan, keel-verify, keel-distill, keel-mem, keel-migrate
```

`keel init` preserves user text outside the managed `AGENTS.md` markers and never overwrites an existing `.keel/config.yaml` unless you explicitly pass `--reset-config`.

For Claude Code, run `keel init --claude` to create its `CLAUDE.md` entry file. If the file already exists, plain `keel init` adds the block while keeping your notes.

### Prompt for your coding agent (new repository)

```text
Initialize Keel in this repository using the installed `keel` CLI (verify `keel --version` is 5.0.0). Complete all steps without pausing, and do not run `git commit` or `git push`:

1. Run `keel init`.
2. Review `.keel/config.yaml`: replace or add real `verify.gates` commands based on the repo manifests and CI workflows (add `paths` on module gates in monorepos). If this is a brand-new empty repo with no build scripts yet, leave `verify.gates: []` instead of inventing fake commands. Add any existing ADR directory (e.g. `docs/adr`) to `memory.sources`.
3. Only add `.keel/rules/` entries via `keel rules add --paths` for non-obvious traps, negative constraints, or external quirks that cannot be enforced by a gate or inferred from nearby code (10-20 lines each). Do not write generic style guides or directory summaries; zero rules is fine for a fresh repo.
4. Run `keel doctor`, `keel rules check --strict`, and (if gates exist) `keel verify`.
5. Summarize what was initialized, the configured gates, any rules added, and verification results.
```

### Work across several repositories

From the base repository, start without adding any permanent configuration. Replace the paths with checkouts you actually have:

```sh
keel rules match /work/app/src/client.rs /work/shared-sdk/src/lib.rs /ops/services/deploy.yml
keel task create "Update shared interface" --repo ../shared-sdk --repo /ops/services
# Replace the example ID with the ID returned by task create.
keel verify --task 2026-12-07-update-shared-interface --git
keel mem search "shared interface" --scope linked --repo ../shared-sdk --repo /ops/services
```

Record recurring links in `.keel/config.yaml` using top-level `repos` ([configuration example](./architecture)). Then use `keel verify --linked` or `keel task list --linked`. Unavailable configured links are reported and skipped, so a partial checkout still works. IDE clients can also expose several workspace folders through MCP without changing the file.

## Try Compact without installing hooks

```sh
keel rewrite 'cd app && npm test'
keel run --compact -- git status
keel output list
```

`keel rewrite` prints an offline proposal without executing it. `run --compact` runs the command once. In Keel 5.0.0 the default `compact` profile summarizes eligible output for people. Use `keel run --full -- git status` for exact output. Windows supports `.cmd` and `.bat`, using Node directly for recognized npm, pnpm, yarn and npx shims and `cmd.exe` as the batch fallback.

**Check storage before running sensitive commands.** Eligible originals can contain secrets and are saved locally as plain text. Use `KEEL_COMPACT_STORAGE=counts` for measurements only or `off` to disable storage. To [recover a saved output](../compact-storage.md), copy a unique prefix of at least 8 lowercase hex characters from `keel output list` into `keel output show <id> --full`. The shared LRU cache defaults to 256 MiB. A saved transcript can supply a short stderr hint when the display is truncated or the command fails.

### Enable automatic rewriting

```sh
keel compact init --dry-run
keel compact init --host claude,codex --dry-run
keel compact init --local --host cursor --dry-run
```

`keel compact init` defaults to detected user installations. Review one preview, then repeat that command without `--dry-run` to install. Supported hosts are Claude Code (Bash and PowerShell), Codex, Antigravity, OpenCode (V1 and V2 plugin), Cursor and Gemini CLI. `--local` without `--host` selects all six in the repository. Use `--status` or `--uninstall` with the same scope and selection. [Review permissions and any RTK conflict](../compact-hooks.md) before switching. Neither `keel init` nor `keel update` installs hooks.

No configuration file is required. [Set profiles and custom filters](../compact-profiles.md) in `~/.config/keel/compact.toml` or override individual keys in `.keel/compact.toml`. To keep the older block display after upgrading, set `profile = "balanced"`.

## Upgrade to Keel 5.0.0 {#upgrade}

### Once per machine

Check `keel --version` and the active executable with `Get-Command keel -All` on Windows or `type -a keel` in Bash or zsh. Keep the original installer. Choose just one of the following commands in PowerShell 7, Bash or zsh.

**npm (Node.js 20+):**

```sh
npm install -g @pdxxxx/keel@5.0.0 && keel --version
```

**Cargo (Rust 1.89+):**

```sh
cargo install --git https://github.com/pdxxxx/keel.git --tag v5.0.0 --locked --force && keel --version
```

In Windows PowerShell 5.1, run the two commands separately. For a standalone installation, download the matching [release asset](https://github.com/pdxxxx/keel/releases/tag/v5.0.0), check it against `SHA256SUMS.txt` and replace the existing executable.

Expect `keel 5.0.0`. If the old version still runs, check PATH order, the npm launcher's `KEEL_BINARY` override and any absolute MCP command paths. Restart persistent Keel MCP servers and refresh the client's tool list.

### Once per project, if needed

`keel update` refreshes repository templates, not the executable. In initialized projects, preview with `keel update --dry-run` and review local customizations first.

```sh
keel update
keel doctor
keel rules check --strict
keel verify --plan
```

The update refreshes managed blocks, the rules index and standard skills. It preserves configuration, user rules and tasks. If your team already committed the updated templates, pull them and run the checks. Review commands before running `keel verify` and inspect `coverage` and `gaps`.

Upgrading from 4.0 adds `keel-align` and refreshes the managed guidance. Existing tasks keep working. Add `## Open Questions` to a spec when needed. [Host reminders](./commands.md#keel-hook) remain opt-in.

From 3.x: `--lock-root` defaults to project memory. MCP clients must send `gates`, `paths` and `repos` as string arrays and correlate replies by request ID. Correct unknown rule fields such as `path` instead of `paths`.

### Copy into your coding agent

```text
Upgrade the active Keel installation on this machine to 5.0.0. Check the version, all PATH matches and any MCP command paths. Keep the existing installer. Use npm install -g @pdxxxx/keel@5.0.0 for npm, or cargo install --git https://github.com/pdxxxx/keel.git --tag v5.0.0 --locked --force for Cargo. For standalone binaries verify the asset against the release manifest.
Check keel --version in a fresh shell and serverInfo.version on a newly started MCP server. Do not interrupt active sessions; report any host restart needed.
Only in this initialized repository, preview keel update --dry-run and protect local edits before refreshing managed files. Do not reset configuration, commit or push. Run keel doctor, keel rules check --strict and keel verify --plan. Review gate commands before running keel verify. Report the actual path, version, failures and coverage gaps.
```

## Day-to-day usage

Start a session with `keel context` (or `keel context --linked` for directly associated repositories). It is read-only and includes open tasks, Git changes, relevant rule bodies, recent sessions, and hotspots. When you need just one rule, run `keel rules show <id>`.


- When the goal is unclear, use `keel-align` to check facts and confirm choices before editing. It creates no files. Use `keel-plan` afterward if you need a durable task. [Prompt reminders](./commands.md#keel-hook) are optional.
- **Small edits**: check `keel context --paths <file>`, make the edit, run `keel verify --git`. No task folder needed.
- **Multi-step work**: run `keel task create "Refactor session refresh" --slug session-refresh`, keep goals and acceptance criteria in `spec.md`, and `keel task archive <id>` when done.
- **Capturing lessons**: promote checks to `.keel/config.yaml` when automatable; otherwise run `keel rules add <id> --summary "..." --paths "..." --body "..."`.

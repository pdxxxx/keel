# Optional shell compaction

**Off by default, independently for Claude Code, Codex and Antigravity.** This is separate from prompt and session reminders. `keel init`, `keel update` and ordinary `keel hook install --target …` never enable it. Use it only with a trusted `keel` on the host's `PATH` that supports both the selected hook and `keel run --compact -- …`, and with normal, unaliased Git and Cargo executables.

| Host | Behavior |
| --- | --- |
| [Claude Code `PreToolUse`](https://code.claude.com/docs/en/hooks#pretooluse) | `updatedInput` alone leaves the permission check to Claude Code **on the updated command**. Keel never returns a permission decision. A fresh prompt for the wrapper is possible. |
| [Codex `PreToolUse`](https://developers.openai.com/codex/hooks#pretooluse) | Only a matching rewrite includes the required `permissionDecision: "allow"` together with `updatedInput`. Keel never emits a standalone allow, answers `PermissionRequest`, trusts hooks or changes approval settings. |
| [Antigravity native hooks](https://antigravity.google/docs/hooks/) | The `run_command` matcher changes only `overwrite.CommandLine`. It never returns a decision or permission override. The host can ask or decline; headless sessions may not be able to prompt. |
| Other hosts or tool names | No compact rewrite. Existing reminder support is unchanged. |

## Preview and manage

From a marked repository (`.keel/config.yaml` or `.git`):

```sh
keel hook install --host codex --compact --dry-run
keel hook install --host codex --compact
keel hook status --host codex --compact
keel hook uninstall --host codex --compact

keel hook status --host claude --compact
keel hook install --host claude --compact --dry-run
keel hook install --host claude --compact
keel hook uninstall --host claude --compact --dry-run
keel hook uninstall --host claude --compact

keel hook install --host antigravity --compact --dry-run
keel hook status --host antigravity --global --compact
```

### Claude Desktop Code

`--host claude-desktop-code` names the same registration as `--host claude`.
It is not another file or another registered hook. For local Code sessions
that use the PowerShell tool, preview the shared opt-in:

```sh
keel hook install --host claude-desktop-code --global --compact --powershell --dry-run
keel hook status --host claude-desktop-code --global --compact --json
```

Omit `--dry-run` to apply. A plain install preserves existing PowerShell opt-in;
to revert to Bash-only, uninstall and reinstall this Compact registration
without the flag. Keel never changes trust or permission mode. PowerShell
uses the same restricted command checks and requires a matching explicit
registration. This does not add shell hooks to Chat or Cowork.
See [Desktop setup](./claude-desktop.md).

### Check and repair several hosts

```sh
keel doctor --global
keel doctor --global --probe --json
keel hook install --global --host codex,claude,antigravity --compact --with-reminder --dry-run
```

Select only hosts you use. Remove `--dry-run` to install or repair all six registrations.
Use `uninstall` with the same options for removal. The command preflights every
selected registration before applying them in order. If a later filesystem write fails,
check status and rerun after correcting it. Explicit `--compact` alone leaves
reminders unchanged. No command grants trust, installs MCP servers or changes policies.

`doctor --global` inspects user-level registration, current executable version,
the selected project's automatic reporting setting and Codex trust records.
`recorded` means a trust hash exists for that slot, not that the running host
accepts the current command. `--probe` additionally negotiates an MCP session and
lists tools on supported IPv4 loopback Magpie routes; it never calls a tool,
uploads repository contents, forwards credentials or starts a configured command.
Direct MCP entries are reported as configuration only. Restart a long-lived
MCP process through its host after upgrading the CLI.

Antigravity uses `.agents/hooks.json` for the project, or
`~/.gemini/config/hooks.json` for global CLI and app hooks. Its `SessionStart`
reminder uses `injectSteps`. A new conversation is needed to test it. A
disallowed shell command is not an invitation to bypass host policy.

Codex and Claude project settings are `.codex/hooks.json` and `.claude/settings.json`, respectively. Add `--global` consistently to target the same path under your home directory. Choose one scope for Codex. Project settings can affect collaborators; do not commit a shared opt-in without their agreement. Redirected `CODEX_HOME` and `CLAUDE_CONFIG_DIR` are checked for conflicts but are not global edit targets. `--target` is an alias for the same selector. No `all` compact install or uninstall is available. `status --compact` lists supported hosts only. `installed` describes the selected file, not a live host or a guarantee that an input will be rewritten. A preview shows planned file changes and the pre-edit registration state.

In Codex, inspect `/hooks` and review the exact registration before trusting it. Reload the host as needed. A registration can be present but untrusted or disabled. Review command policies for **both** the original and wrapped commands before opting in. If they should not differ, keep using explicit commands. Do not add a blanket allow for `keel run`.

The normal reminder and its uninstall remain independent. Repository ablation removes both project registrations in the existing verified snapshot transaction; restore retains conflict checks. Trellis cleanup keeps both Keel registrations. Neither operation manages global registrations. If `CLAUDE_CONFIG_DIR` points to the project's `.claude` directory, its `settings.json` is user-owned. Project edits refuse it, ablation and migration exclude it, and restore or rollback will refuse a snapshot that would overwrite or recreate it, even with `--force`. Return to the original settings scope before retrying a restore.

## RTK coexistence and rollback

1. **Keep RTK:** do nothing to it. Use ordinary Keel reminders or invoke the Keel runner manually. Do not stack automatic shell rewriters. Keel neither invokes RTK nor edits or removes its registrations.
2. **Check the active scopes:** inspect `/hooks`, including plugins and managed or command-line overrides. For [Claude](https://code.claude.com/docs/en/settings#settings-files), Keel checks project `.claude/settings.json`, `.claude/settings.local.json` and the effective user `settings.json`. For Codex it checks project and user `hooks.json` for RTK shell hooks and conservatively checks the corresponding `config.toml` for both `PreToolUse` and RTK markers. A conflict refuses installation (including previews) without writes. It can also suppress a rewrite after installation. `--global` checks the current project, not every project on the machine.
3. **Switch deliberately:** only if authorized, save the prior settings and use RTK's own management process to disable its competing rewrite in the relevant scopes. Reload the host and verify RTK is inactive before previewing and installing Keel. Never bypass a permission prompt, add broad allow rules or change sandbox policy to enable this feature.
4. **Roll back:** uninstall only `--compact` in the scope where it was installed. Check both local and global status, then restore the previous RTK registration using its own management process and reload the host. Uninstall does not require first disabling a newly detected RTK hook.

Detection is conservative, not a shell interpreter. A reference to RTK may cause a refusal. Arbitrarily renamed scripts, external plugins, managed and session settings, shell functions, aliases and `PATH` substitutions cannot all be inferred from these files. Leave the feature off if resolution or permission equivalence is uncertain. A rule for `git` need not match `keel run …`.

## What is rewritten

```mermaid
flowchart LR
    Host[Shell tool request] --> Hook[Keel compact hook]
    Hook -->|unsupported, conflict or uncertainty| Original[No change]
    Hook -->|Claude| Updated[updatedInput only]
    Hook -->|Antigravity| Changed[overwrite.CommandLine only]
    Hook -->|Codex| Paired[updatedInput + PreToolUse allow]
    Original --> Check[Host permission checks]
    Updated --> Check
    Changed --> Check
    Paired --> Check
```

Codex and Claude use `^Bash$`; Antigravity uses `run_command`. The hook is
`keel hook emit --host <host> --compact` for `PreToolUse` only. All three validate
command-specific arguments. Examples, not unrestricted prefixes:

| Area | Accepted examples |
| --- | --- |
| Git | `git -C crates/api status -sb`, `git diff -U0 HEAD~1 -- "src/file name.rs"`, `git --no-pager log --graph --oneline -12`, `git show --stat HEAD` |
| Search | `rg -n -C2 --type rust 'pub fn' src`, `rg -n --glob '*.rs' -e read -e write src`, `git grep -n -E 'fn (read\|write)' -- src` |
| Rust | `cargo test --package=api --test login -- --skip slow --test-threads=1`, `cargo check --workspace --exclude demo -j4`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check` |
| Python | `python -m pytest --tb=short -k 'auth and not slow'`, `python -m unittest discover -s tests -p 'test_*.py'`, `uv run --no-sync pytest -q`, `python -m ruff check src`, `mypy --strict src` |
| JavaScript | `node --test --test-concurrency=2 npm/test.mjs`, `bun test -t 'read file'`, `bun run typecheck`, `deno lint src`, `deno fmt --check src` |
| Local Node tools | `node node_modules/typescript/bin/tsc --noEmit -p tsconfig.json`, `node node_modules/eslint/bin/eslint.js src`, `node node_modules/vitest/vitest.mjs run` |
| Go and .NET | `go test ./... -run '^TestLogin' -count=2 -timeout=30s`, `go vet ./...`, `go build ./...`, `dotnet test -c Release --no-build -v minimal` |
| Native builds | `cmake --build build --config Release --parallel 4`, `ctest --test-dir build --output-on-failure`, `ninja -C build -j4`, `make test`, `swift test --filter ParserTests` |
| Unix only | `mvn -B verify`, `gradle test --no-daemon`, `npm run build`, `pnpm typecheck`, `yarn run test:unit` |
| More tests and checks | `cargo nextest run --workspace`, `rustfmt --check src/lib.rs`, `python -m black --check src`, `flake8 src`, `zig build test`, `bazel test //app:unit`, `meson test -C build`, `php -l src/app.php`, `ruby -c app.rb` |
| JS checks | `node node_modules/jest/bin/jest.js --ci --runInBand`, `node node_modules/prettier/bin/prettier.cjs --check src`; Unix also supports direct `tsc --noEmit`, `eslint src`, `vitest run`, `jest --ci` and `prettier --check src` |
| Dependencies and history | `git branch -vv`, `git worktree list`, `git stash list`, `cargo tree --locked`, `uv pip list`, `python -m pip check`, `poetry check --lock`, `go list -m all`, `dotnet list package` |
| More Unix tools | `grep -rn 'fn run' src`, `npm ls --depth=0`, `pnpm why typescript`, `bundle exec rspec spec`, `phpunit tests`, `mix test`, `flutter analyze lib`, `dart test` |

Use trusted repositories: builds, tests and project-local tools may run project code. Windows package-manager scripts are not native executables; Keel does not insert `cmd /c` or PowerShell. Only the listed local Node entry points are recognized. `uv run` requires `--no-sync` followed by a supported Python tool.

Use one ASCII space between arguments (at most 48 arguments including the program, 2048 bytes total). A whole search pattern, filter or relative path may be quoted with single or double quotes. On Windows, relative paths such as `.\src\compact` are accepted. The original command is preserved, including quotes. No adjacent quote fragments, variables, shell substitutions, parent-directory paths or unquoted wildcards. Absolute paths are not generally accepted; the host checks below allow `df` on `/` and specific files below `/var/log`. Use `--full` or no wrapper for exact output. Extra tool families use the `log` storage bucket; short output may be unchanged.

For example, `cargo test --locked` becomes `keel run --compact -- cargo test --locked`. The explicit capture flag matters when the host pipes stdout. The host, not the hook, decides whether to run it. To deliberately request the original output, use `keel run --full -- cargo test --locked`. No wrapper is rewritten twice.

```json
{"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":{"command":"keel run --compact -- git status","description":"Inspect changes","timeout":30000}}}
```

**Claude:** accepts an existing `default` or `bypassPermissions` mode. Supported `description`, `timeout` (1–600000 ms), `run_in_background: false` and `dangerouslyDisableSandbox: false` fields survive intact. Shell permission rules, configured sandbox policies and disabled hooks cause a no-op.

**Antigravity:** only an unambiguous local workspace with a matching registration is eligible. Daemons, sandbox bypasses, competing RTK hooks, detected shell policies and unrecognized fields are left alone.

**Codex CLI 0.180.0:** [`exec_command` reports `Bash`](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/tools/handlers/unified_exec/exec_command.rs#L415-L463) even when the shell is PowerShell. Only the host's `{ "command": "..." }` input is accepted. Keel requires a single detected registration, Codex event metadata and a matching process and command directory. Remote targets, recorded reviews and literal `PowerShell` tool names pass through. The [host reports](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/hook_runtime.rs#L1128-L1136) `default` or `bypassPermissions` (approval policy `never`); Keel reads but never sets this mode. Only the command changes. The [parser](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/hooks/src/engine/output_parser.rs#L162-L184) treats the pair as an input change, not a `PermissionRequest` response.

```json
{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"command":"keel run --compact -- git status"}}}
```

All three handlers leave unknown fields, active background or sandbox overrides, other permission modes, interactive or machine-output flags, other commands, wrappers, privilege prefixes, assignments, unrecognized quoting, escapes, substitutions, pipes, chains and redirects unchanged.

Dispatch is read-only: no subprocesses, network client, logs, history or sync. Claude uses `CLAUDE_PROJECT_DIR` or the process working directory. Codex checks its working directory. Antigravity validates `cwd` and `workspacePaths` because its hook may run outside the project. Limits: one complete JSON object through EOF within a 250 ms work budget, 64 KiB stdin, 512 KiB per settings file and 16 KiB response. Invalid or duplicate-key JSON, unavailable settings, timeout or uncertainty yield `{}` and exit 0. This fail-open behavior applies to the **hook**, not to a missing or incompatible runner after the host accepts a rewrite.

With or without a hook, request `keel run --compact -- cargo test --locked` explicitly for human-readable captured output. Use `keel run --full -- cargo test --locked` to inherit the streams. By default the runner saves eligible development output locally as plain text, including secrets. Use [`keel output list`](./compact-storage.md) to find new IDs without rerunning. Set `KEEL_COMPACT_STORAGE=counts` or `off` in the host environment before handling sensitive output.

The hook does not contact the service. After execution, the runner can
[report aggregate counts](./compact-storage.md#automatic-and-manual-sync)
for registered projects. Set `KEEL_COMPACT_AUTO_SYNC=off` to disable scheduling.

## Operations and CI

The three hooks recognize **individual, finite queries**, not entire tools. The hook does not run a query or contact the target. The host still controls whether to execute the proposed command, using the original CLI environment and credentials. Review project tooling, CLI profiles and host policies before opting in.

| Workflow | Accepted forms (examples) |
| --- | --- |
| Docker and Podman | `docker ps -a --filter status=running`, `docker image ls --digests`, `podman system df`, `docker stats --no-stream`, `docker logs --tail 100 api` |
| Compose | `docker compose -f compose.yml ps`, `docker-compose images`, `docker compose logs --tail=200 --since 10m api` |
| Kubernetes | `kubectl get pods -A -o wide`, `kubectl -n dev get deploy,svc`, `kubectl top nodes`, `kubectl events --types Warning`, `kubectl describe service/api`, `kubectl logs deployment/api -c app --tail=100`, `kubectl rollout status deployment/api --watch=false` |
| Helm | `helm list -A`, `helm history api -n dev --max 5`, `helm lint charts/app --strict` |
| Services and logs | `systemctl --no-pager status api.service`, `systemctl list-units --failed`, `journalctl -u api.service -n 80 --no-pager`, `tail -n 100 /var/log/nginx/error.log`, `head -n 30 app.log` |
| Host resources | `df -h /`, `du -sh build`, `free -h`, `uptime`, `lsblk -f`, `tasklist /svc`; Unix also supports `ps -e`, `vmstat -s`, `iostat -x` |
| CI and reviews | `gh run list --limit 10`, `gh run view 123 --exit-status`, `gh pr checks 42`, `gh issue list`, `gh release list`, `glab ci list --per-page 10` |
| Hosted builds | `aws codebuild list-builds --output table --no-cli-pager`, `aws codepipeline list-pipelines --output table --no-cli-pager`; Unix also supports `gcloud builds list --limit 10` and `az pipelines runs list --top 10 -o table` |
| Infrastructure checks | `terraform validate -no-color`, `tofu fmt -check -recursive infra`, `ansible-playbook --syntax-check site.yml`, `ansible-lint --offline roles`, `shellcheck scripts/build.sh`, `yamllint .`, `hadolint Dockerfile`, `actionlint` |

Container logs, `kubectl logs`, `journalctl` and log-file tails/heads need an explicit line count from 1 to 10,000. This limits which requests are rewritten, not the number of returned lines across services. Never add a follow or watch flag. `systemctl status` requires a named unit. Kubernetes resources and output modes are allowlisted: Secret and ConfigMap reads, Pod descriptions, raw requests, JSON, YAML and templates are excluded. Deploys, restarts, deletion, interactive sessions, credential commands and unrecognized options are not rewritten. A no-op leaves the original request to the host; it does **not** block execution.

**Storage:** for these recognized operations and plain dependency/branch tables, the default is measurements only, with no recovery ID. `KEEL_COMPACT_STORAGE=full` explicitly opts into unredacted local transcripts; `off` disables recording. This is not output redaction. Avoid sending sensitive logs to an agent. Fully interactive terminals pass operations through without reduction.

---
id: no-orchestration-lockin
summary: Leave orchestration to hosts and limit interception to explicit fail-open Compact rewrites
severity: invariant
paths:
  - src/**
---

# Zero orchestration lock-in

Hosts own sub-agent roles, worktrees, scheduling, tool execution and approvals.
Never prescribe a topology or intercept tools generally. `keel init` and `keel update`
must never install hooks. Only an explicit `keel hook install` may register reminders.
Keep prompt and session reminders read-only and fail open (exit 0).

## Compact exception

Require `keel compact init` or `keel hook install --host <host> --compact`.
Reminders alone never opt in. Limit changes to shell input. Use the shared offline
lexical engine (`keel rewrite` / `crate::compact::rewrite_command`) to insert
`keel run --compact --` at eligible command positions. For a recognized display
pipeline, keep the original stages in the host shell and filter only the final
text with `keel compact --format`. Apply blacklist exclusions and respect explicit
host `permissions.deny` for every stage, including the wrapper or added filter.
A matching denial anywhere vetoes the whole proposal. Keep handlers read-only
and fail open on uncertainty (JSON hooks return `{}` and exit 0). Never execute
the proposed command in the hook.

- Claude Code (Bash and PowerShell) and Codex may pair `permissionDecision: "allow"`
  only with the exact matching `PreToolUse` rewrite in `updatedInput`.
- Antigravity may overwrite only `run_command`'s `CommandLine`.
- Cursor (`beforeShellExecution` or shell `preToolUse`) and Gemini CLI (`BeforeTool`)
  may return an allow only with the corresponding rewritten shell input.
- OpenCode uses a managed TypeScript plugin for V1 `tool.execute.before` and V2
  `execute.before`. Call `keel rewrite --stdin` and leave authorization to the host.

Never emit a standalone `allow`, answer `PermissionRequest`, change host trust or
weaken approval policy. Only explicit `--replace-rtk` may remove competing RTK
JSON hook entries. Verify a byte-for-byte backup before writing the replacement.
Leave shared commands, other scopes and foreign plugins untouched.

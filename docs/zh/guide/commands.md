# 命令参考

全局选项（适用于所有命令）：

- `-C, --root <PATH>`：指定目标仓库或其内部任意子目录
- `--json`：输出机器可读 JSON

## `keel init`

```sh
keel init [-f | --force] [--reset-config] [--no-skills] [--no-detect] [--claude]
```

创建 `.keel/`、自动探测常见校验脚本（`package.json`、`Cargo.toml`、`go.mod`、`pyproject.toml`）、严格成对校验并更新 `AGENTS.md` 托管块，以及安装 5 个标准 skills（`keel-plan`、`keel-verify`、`keel-distill`、`keel-mem`、`keel-migrate`）。即使传 `--force`，除非显式 `--reset-config`，不会覆盖已有 `.keel/config.yaml`。

已有 `CLAUDE.md` 会写入同样的托管块，保留正文及 LF 或 CRLF 换行。若文件不存在，可用 `--claude` 创建。

## `keel update`

```sh
keel update [--dry-run] [--no-skills]
```

刷新 `AGENTS.md` 托管块、`CLAUDE.md` 中已有的托管块、`.keel/rules/index.md` 和 `.agents/skills/keel-*/SKILL.md`，不修改 `.keel/config.yaml`、用户规则或任务。

## `keel doctor`

```sh
keel doctor
```

校验 `.keel/` 结构与 `.keel/config.yaml`，检查 `AGENTS.md` 和 `CLAUDE.md` 中的托管标记及 `git` 可用性，并运行 `rules check --stale`。标记缺半边、格式错误或与 Trellis 块重叠时返回非零退出码。

## `keel rules`

```sh
keel rules list
keel rules match [paths...] [--git] [--staged] [--base <ref>] [--no-global]
keel rules add <id> --summary <text> [--severity invariant|guideline|adr] [--paths <glob...>] [-f]
keel rules check [--stale] [--strict]
```

`check --stale` 告警死路径 glob、超过 80 行的过长规则与超过 5 条的全局规则（`--strict` 遇告警即返回非零退出码）。

## `keel task`

```sh
keel task create <title> [--slug <slug>]
keel task list [--all] [--status open|done]
keel task show <id>
keel task done <id>
keel task reopen <id>
keel task archive <id>
```

`create` 用当天日期生成 ID。归一化后的 slug 若已有日期前缀，先剥离，再把正文截到 48 字符；只有日期则回退为 `task`。`done` 返回 `distillHint`，提示如何把本次经验固化成门禁或规则，有交集时附上最多三个 Git 热点路径。归档任务位于 `.keel/tasks/archive/<id>/`，可用 `keel task show archive/<id>` 读取。

## `keel verify`

```sh
keel verify [-g | --gate <name...>] [--git] [--staged] [--base <ref>] [--fail-fast] [-j | --jobs <N|auto>]
```

以有界并发运行已选门禁。命令行 `-j, --jobs <N|auto>` 优先于 `.keel/config.yaml` 中的 `verify.jobs`。默认 `auto` 取可用 CPU 数和选中门禁数的较小值；`--jobs 1` 恢复串行。

`serial: true` 让单个门禁按配置顺序独占执行；同一 `group` 的门禁在一次验证内不会重叠。`--fail-fast` 在发现失败后停止启动新门禁，并取消当前仍运行的其他门禁进程组。取消项标记为 `cancelled: true`、`passed: false`。

结果仍按配置顺序排列，并报告 `jobs`、`wallMs` 和每项的 `startedAtMs`。原有 `paths` 增量筛选（`--git` / `--staged` / `--base`）、门禁 `timeoutMs`（默认 120s，结束该进程组并返回 `exitCode: 124`）以及 `maxOutputChars`（默认 16,000，保留日志末尾）仍适用。
## `keel hotspots`

```sh
keel hotspots [--commits <n>] [--limit <n>]
```

按近期提交频率与 bugfix/revert 次数对现存文件排名（`score = fixTouches * 3 + touches`），嵌套 monorepo 下同样精准对齐路径。

## `keel mem`

```sh
keel mem sources [--source <name>]
keel mem sessions [--source <name>] [--scope project|all] [-n | --limit <count>]
keel mem search <query> [--source <name>] [--scope project|all] [-n | --limit <count>] [--exclude-session <ID>]... [--include-active]
keel mem show <sessionId> [-n | --limit <count>]
```

合法来源为 `keel`（任务和规则）、`claude`、`codex`、`opencode`、`antigravity`、`gemini` 和 `custom`。其他非空值会报错。

每个会话只返回得分最高的一条；默认 `--scope all` 会统一给本仓库命中加权，包括 Keel 与自定义文档。检索跳过搜索命令的回显，并按 `KEEL_MEM_EXCLUDE_SESSION`、`CLAUDE_SESSION_ID`、`CODEX_THREAD_ID` 自动排除会话。`--exclude-session <ID>` 可重复使用，支持完整 ID、ID 后缀或 transcript 文件名 stem 的一部分；`--include-active` 只关闭自动排除。`show` 仍读取原始轮次。

## `keel migrate`

```sh
keel migrate scan
keel migrate plan
keel migrate cleanup [--dry-run] [--state-dir <dir>]
keel migrate rollback [--dry-run] [--force] [--state-dir <dir>]
```

盘点并安全清理冲突旧框架配置（完整覆盖 Trellis 的 `.trellis/`、`AGENTS.md`、`CLAUDE.md`、`.agents/skills/trellis-*`、`.claude/`、`.codex/`、`.cursor/`、`.gemini/`，以及 `.cursorrules`、Windsurf、Spec-Kit、BMAD），外部 SHA-256 备份保护、支持无损回滚。

## `keel ablate` 与 `keel restore`

```sh
keel ablate [--dry-run] [--state-dir <dir>]
keel ablate status [--state-dir <dir>]
keel restore [--dry-run] [--force] [--state-dir <dir>]
```

将 Keel 相关文件临时移入外部 SHA-256 校验快照以做 A/B 对比，随后逐字节恢复。`AGENTS.md` 和 `CLAUDE.md` 只剥离 Keel 块，剥离后为空才删除文件。

## `keel mcp`

```sh
keel mcp [--root <path>] [--lock-root]
```

启动内置 stdio JSON-RPC 2.0 MCP 服务，暴露全部 13 个工具。

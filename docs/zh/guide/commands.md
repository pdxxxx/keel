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

### 跨仓工作流

本仓始终是起点。可重复用 `--repo <名称|路径>` 临时加入仓库，或用 `--linked` 加入配置中直接关联的仓库。两者可组合，并按规范路径去重。非绝对的仓库路径相对于本仓根。

- 未用 `-C` 时，`keel rules match` 会分别为各绝对路径发现仓库，跨仓返回 `projects[{root,rootFallback,targets,matched}]`。当前目录只是无仓库标记的父目录也可以。单仓仍返回 `targets` 和 `matched`。显式用 `-C` 时，根外路径报错。带 Git 筛选时，`--linked` 和重复的 `--repo` 会按各仓 Git 差异分别匹配。
- 用 `keel task create --repo` 把关联仓写入任务元数据，单一 `spec.md` 会加上 **Linked Repositories** 小节。`task list --linked` 或 `--repo` 会标出任务所属仓库及根路径。可用 `task show sdk:<id>` 跨仓读取，或在选定仓库中查唯一 ID；重名时必须加仓库前缀。
- `keel verify --task <id>` 从本仓读取任务并带上任务记录的仓库。可以组合 `--linked`、重复的 `--repo` 和一个 Git 筛选条件。各仓使用自己的配置和 Git 工作树；多仓报告含 `repos`，必要时含 `skippedRepos`。fail-fast 或取消后不再启动后续仓库。普通单仓输出不变。
- `mem search` 和 `mem sessions` 支持 `--scope linked` 及重复的 `--repo`。联动包括本仓；打开会话的目录不在选定仓库时，会话也可凭结构化操作证据归属到选中的仓库。普通全局检索默认值不变。

## `keel rules`

```sh
keel rules list
keel rules match [paths...] [--git | --staged | --base <ref>] [--linked] [--repo <name|path>]... [--no-global] [--body]
keel rules show <id>
keel rules add <id> --summary <text> [--severity invariant|guideline|adr] [--paths <glob...>] [-f]
keel rules check [--stale] [--strict]
```

`check --stale` 告警死路径 glob、超过 80 行的过长规则与超过 5 条的全局规则（`--strict` 遇告警即返回非零退出码）。

`rules match --body`（MCP `includeBody: true`）返回去掉 YAML frontmatter 和首尾空白的规则正文，跨仓分组也适用。省略时保持简短摘要。`rules show <id>` 按精确 ID 返回元数据和正文，找不到或 ID 不唯一时报错。

## `keel task`

```sh
keel task create <title> [--slug <slug>] [--repo <name|path>]...
keel task list [--all] [--status open|done] [--linked] [--repo <name|path>]...
keel task show <id|repo:id> [--linked] [--repo <name|path>]...
keel task done <id>
keel task reopen <id>
keel task archive <id>
keel task link <id> --repo <name|path> [--repo <name|path>]...
keel task unlink <id> --repo <name|path> [--repo <name|path>]...
```

`create` 用当天日期生成 ID。归一化后的 slug 若已有日期前缀，先剥离，再把正文截到 48 字符；只有日期则回退为 `task`。`done` 返回 `distillHint`，提示如何把本次经验固化成门禁或规则，有交集时附上最多三个 Git 热点路径。归档任务位于 `.keel/tasks/archive/<id>/`，可用 `keel task show archive/<id>` 读取。

`link` 和 `unlink` 都需要至少一个 `--repo`。关联时验证仓库、遵守 MCP 的锁定根，并按规范仓库路径去重。解除关联可按已保存的别名或匹配路径执行，即使本机已没有该检出。二者只更新 `meta.json`，不改用户编辑的 `spec.md`。

## `keel verify`

```sh
keel verify [-g | --gate <name...>] [--git] [--staged] [--base <ref>] [--fail-fast] [-j | --jobs <N|auto>] [--linked] [--repo <name|path>]... [--task <id>]
```

以有界并发运行已选门禁。命令行 `-j, --jobs <N|auto>` 优先于 `.keel/config.yaml` 中的 `verify.jobs`。默认 `auto` 取可用 CPU 数和选中门禁数的较小值；`--jobs 1` 恢复串行。

`serial: true` 让单个门禁按配置顺序独占执行；同一 `group` 的门禁在一次验证内不会重叠。`--fail-fast` 在发现失败后停止启动新门禁，并取消当前仍运行的其他门禁进程组。取消项标记为 `cancelled: true`、`passed: false`。

结果仍按配置顺序排列，并报告 `jobs`、`wallMs` 和每项的 `startedAtMs`。原有 `paths` 增量筛选（`--git` / `--staged` / `--base`）、门禁 `timeoutMs`（默认 120s，结束该进程组并返回 `exitCode: 124`）以及 `maxOutputChars`（默认 16,000，保留日志末尾）仍适用。

`env` 为单个门禁注入字符串环境变量；键不能为空，且不得含 `=` 或 NUL。`os` 可列 `windows`、`macos`、`linux` 或 `unix`（匹配 macOS 和 Linux）。平台不匹配的门禁列到 `skipped`，不算失败。

## `keel hotspots`

```sh
keel hotspots [--commits <n>] [--limit <n>]
```

按近期提交频率与 bugfix/revert 次数对现存文件排名（`score = fixTouches * 3 + touches`），嵌套 monorepo 下同样精准对齐路径。

## `keel mem`

```sh
keel mem sources [--source <name>]
keel mem sessions [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--no-worktrees]
keel mem search <query> [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--exclude-session <ID>]... [--include-active] [--since <date|duration>] [--role <user|assistant|artifact>] [--per-session <N>] [--no-worktrees]
keel mem show <sessionId> [-n | --limit <count>]
```

合法来源为 `keel`（任务和规则）、`claude`、`codex`、`opencode`、`antigravity`、`gemini` 和 `custom`。其他非空值会报错。

跨仓 `keel` 和 `custom` 结果携带所属仓库的 `root`。用 `keel -C <root> mem show <sessionId>` 继续读取，仓库外的自定义记忆目录和临时 `--repo` 选择也适用。

每个会话只返回得分最高的一条；默认 `--scope all` 会统一给本仓库命中加权，包括 Keel 与自定义文档。检索跳过搜索命令的回显，并按 `KEEL_MEM_EXCLUDE_SESSION`、`CLAUDE_SESSION_ID`、`CODEX_THREAD_ID` 自动排除会话。`--exclude-session <ID>` 可重复使用，支持完整 ID、ID 后缀或 transcript 文件名 stem 的一部分；`--include-active` 只关闭自动排除。`show` 仍读取原始轮次。

`mem search` 和 `mem sessions` 默认将 Git 兄弟 worktree 计入 transcript 归属，适用于 `project`、`linked` 及 `all` 中的项目加权；不会重复扫描兄弟 worktree 的 Keel 规则和任务。用 `--no-worktrees`（MCP `includeWorktrees: false`）关闭；MCP 启用 `--lock-root` 时，锁定根外的 worktree 不纳入。

## `keel context`

```sh
keel context [--git | --staged | --base <ref>] [--linked] [--repo <name|path>]... [--no-body] [--sessions <N>] [--hotspots <N>]
```

只读开局摘要包括 `openTasks`、`changedFiles`、`matchedRules`、`recentSessions`、`hotspots`，以及 `root` / `rootFallback` 和关联仓的跳过信息或警告。默认取工作树变更并带规则正文；`--no-body` 只返回摘要。最近会话和热点默认各 5 条，热点只属于本仓。联动时 `changedFiles` 以 `{root, files}` 分组，`matchedRules` 与 `rules match` 同形。有仓库标记但不在 Git 工作树内，Git 结果为空。无仓库标记时按只读回退返回 `rootFallback: true` 和空集合，不扫描 transcript。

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

启动内置 stdio JSON-RPC 2.0 MCP 服务，暴露全部 15 个工具。

# 命令参考

全局选项（适用于所有命令）：

- `-C, --root <PATH>`：指定目标仓库或其内部任意子目录
- `--json`：报告以 JSON 输出；`run` 透传原始流，`compact` 仍是标准输入过滤器

## `keel init`

```sh
keel init [-f | --force] [--reset-config] [--no-skills] [--no-detect] [--claude]
```

创建 `.keel/`、自动探测常见校验脚本（`package.json`、`Cargo.toml`、`go.mod`、`pyproject.toml`）、严格成对校验并更新 `AGENTS.md` 托管块，以及安装 6 个技能（`keel-align`、`keel-plan`、`keel-verify`、`keel-distill`、`keel-mem`、`keel-migrate`）。即使传 `--force`，除非显式 `--reset-config`，不会覆盖已有 `.keel/config.yaml`。

项目说明放在 `keel.md`，`AGENTS.md` 与已有的 `CLAUDE.md` 只保留 `@keel.md` 引用和一句兼容提示，要求未自动展开的宿主读取同目录的文件。可用 `--claude` 创建缺失的 `CLAUDE.md`。保留托管块外的正文及换行，不覆盖未托管的同名 `keel.md`。

## `keel update`

```sh
keel update [--dry-run] [--no-skills]
keel update --global --host codex|claude|antigravity [--dry-run]
```

项目更新将旧版内联说明迁到 `keel.md`，刷新 `AGENTS.md` 托管块、`CLAUDE.md` 中已有的托管块、`.keel/rules/index.md` 和 `.agents/skills/keel-*/SKILL.md`，不修改 `.keel/config.yaml`、用户规则或任务。

全局更新要单独指定宿主，不带 `-C`。用户级说明包含 Compact 规则，放在 `~/.codex/AGENTS.md`、`~/.claude/CLAUDE.md` 或 `~/.gemini/GEMINI.md` 同目录。引用从用户主目录开始（如 `@~/.codex/keel.md`），重定向时明确使用 `CODEX_HOME` 或 `CLAUDE_CONFIG_DIR`。全局说明不要求 Orca 工作树内存在文件。只有项目入口使用 `@keel.md`，请将项目指引和入口一并提交，确保新分支能同时检出。

若入口由 Magpie 管理，Keel 只生成说明文件。为各宿主准备好文件后，仅替换 Magpie Library 中原有的 Keel 部分，保留其他内容。可使用统一的 `magpieInstructions`，也可以将各自的 `magpieHostInstructions` 放进对应宿主的附加指令中，二选一。新开会话读取更新后的指令。这项调整不安装 Hook，也不改变 Compact 命令输出压缩率。

## `keel doctor`

```sh
keel doctor
```

校验 `.keel/` 结构与 `.keel/config.yaml`，检查 `AGENTS.md` 和 `CLAUDE.md` 中的托管标记及 `git` 可用性，并运行 `rules check --stale`。标记缺半边、格式错误或与 Trellis 块重叠时返回非零退出码。

仓库级 Hook 可选。`doctor` 会列出已安装的 Keel 提醒。遇到符号链接或与 Keel 无关的无效 JSON（如带注释的个人配置）时只告警。若损坏的 JSON 含 `keel hook emit` 或 `keel-reminder`，或 Keel 注册项格式有误，检查仍会失败。安装、卸载和 `ablate` 仍拒绝修改符号链接或无效 JSON。

### 跨仓工作流

本仓始终是起点。可重复用 `--repo <名称|路径>` 临时加入仓库，或用 `--linked` 加入配置中直接关联的仓库。两者可组合，并按规范路径去重。非绝对的仓库路径相对于本仓根。

- 未用 `-C` 时，`keel rules match` 会分别为各绝对路径发现仓库，跨仓返回 `projects[{root,rootFallback,targets,matched}]`。当前目录只是无仓库标记的父目录也可以。单仓仍返回 `targets` 和 `matched`。显式用 `-C` 时，根外路径报错。带 Git 筛选时，`--linked` 和重复的 `--repo` 会按各仓 Git 差异分别匹配。
- 用 `keel task create --repo` 把关联仓写入任务元数据，单一 `spec.md` 会加上 **Linked Repositories** 小节。`task list --linked` 或 `--repo` 会标出任务所属仓库及根路径。可用 `task show sdk:<id>` 跨仓读取，或在选定仓库中查唯一 ID；重名时必须加仓库前缀。
- `keel verify --task <id>` 从本仓读取任务并带上任务记录的仓库。可以组合 `--linked`、重复的 `--repo` 和一个 Git 筛选条件。各仓使用自己的配置和 Git 工作树；多仓报告含 `repos`，必要时含 `skippedRepos`。fail-fast 或取消后不再启动后续仓库。单仓结果保留原字段并增加覆盖说明。
- `mem search` 和 `mem sessions` 支持 `--scope linked` 及重复的 `--repo`。联动包括本仓；打开会话的目录不在选定仓库时，会话也可凭结构化操作证据归属到选中的仓库。普通全局检索默认值不变。

## Compact 命令

```sh
keel run --compact -- cargo test --locked
keel run --full -- cargo test --locked
keel compact --format cargo-test < tests.log
keel output list --json
keel output show <id> --lines 1:20
keel gain --project --daily --json
```

[`run`](../../compact-engine.md) 在当前目录按原参数执行一次，默认透传重定向输出。宿主捕获文本供人阅读时可显式加 `--compact`，管道请用 `--full`。`compact` 不执行命令。在有标记的仓库里，`output list` 按保存顺序倒序列出元数据，JSON 为不含路径的数组。`show --full` 读取已保存的完整输出，不重跑。

[本地缓存](../../compact-storage.md)默认明文保存符合条件的完整输出，包含其中的敏感信息。文件沿用操作系统默认权限，大日志可能占满磁盘。敏感操作前请设置 `KEEL_COMPACT_STORAGE=counts` 仅记录统计，或设为 `off` 禁用存储。用户已配置可信服务端时，默认在后台合并上报已注册项目的聚合计数，不发送输出原文。用 `KEEL_COMPACT_AUTO_SYNC=off` 关闭自动上报，或在用户配置的 `context` 下设置 `compactAutoSync: false`。`keel gain --sync` 立即上报当前项目，加 `--dry-run` 只预览。

## Claude Desktop

Chat 和本地 Cowork 可以调用桌面 MCP。使用 [GitHub 发布页](https://github.com/pdxxxx/keel/releases) 上匹配系统和架构的 `.mcpb`，在 Claude Desktop 中安装并选择一个可信项目。扩展自带可执行文件，不需要另装 CLI。也可用已有 CLI 直连。**扩展、直连或其他 MCP 聚合器只选一种**，避免重复注册。

```sh
keel desktop status --probe --json
keel -C <仓库> desktop install --global --dry-run
keel -C <仓库> desktop install --global
keel desktop uninstall --global --dry-run
```

直连与扩展都使用本机项目根目录，默认记忆范围为项目。Cowork 省略 `root` 或传 `.`，不要传虚拟机路径。云端 Cowork 不能使用本机配置。仅连接桌面 MCP 不会启动监听；调用检索仍遵循项目的远端配置。只有受信任的仓库才适合开放任务写入和执行验证。切换直连仓库前先核对 `status`，再用 `uninstall --global` 移除 Keel 管理的条目。不会删除其他服务器、CLI、扩展或项目数据。

本地 Code 共用 Claude Code 配置。不为聊天或 Cowork 注册命令改写。以下预览会同时影响本地 CLI 和 Code 标签页，去掉 `--dry-run` 才写入：

```sh
keel hook install --host claude-desktop-code --compact --with-reminder --global --powershell --dry-run
```

`--powershell` 只在显式安装时将 PowerShell 加入 Bash 匹配范围。省略时保留已有选择。改回只用 Bash，先卸载该 Compact 注册，再不带 `--powershell` 重新安装。权限规则、沙箱和不支持的输入仍可能使改写不生效。

完全退出并重新打开 Claude Desktop。在新对话中仅要求调用 `keel_context` 并核实实际返回的项目。配置文件、扩展清单或进程内自检都不能代替真实调用。[详细说明](../../claude-desktop.md)。

## `keel hook`

用 `keel doctor --global` 查看当前客户端版本、MCP、提醒、自动压缩、Codex 信任记录和自动上报状态。
加 `--probe` 可探测已配置的本机 MCP 工具列表，不调用具体工具。信任记录不代表运行中的宿主一定接受该命令。

```sh
keel hook install --global --host codex,claude,antigravity --compact --with-reminder --dry-run
```

仅选择需要的宿主。去掉 `--dry-run` 才会安装或修复；改用 `uninstall` 可卸载所选注册项。
安装前统一预检，之后按序写入，不改变信任、沙箱或权限策略。Antigravity 在新会话开始时注入提醒，
仅改写 `run_command` 的命令参数；非交互环境可能因无法确认而拒绝执行。

下方注册的是提醒。用 `keel hook install --host codex --compact --dry-run` 预览[命令改写](../../compact-hooks.md)，也可以把 `codex` 换成 `claude` 或 `antigravity`。去掉 `--dry-run` 才会安装。查询或卸载用 `status` 或 `uninstall`，保留相同的 `--host` 和 `--compact`。Codex 仅在命中白名单时收到配对的 `PreToolUse` `allow` 和新输入，Keel 不处理 `PermissionRequest`。请检查宿主信任和包装命令权限，不要与 RTK 自动改写叠加。

三者均支持带参数的单条开发命令，例如 `rg -n -C2 --type rust "pub fn" src`、`git -C crates/api status -sb`、`uv run --no-sync pytest -q`、`node --test --test-concurrency=2` 和 `ctest --test-dir build --output-on-failure`。搜索词、过滤条件或带空格的相对路径可整体加引号；Windows 支持 `.\src\compact` 这类路径。不会自动包装 Windows 的 `.cmd`、`.ps1` 启动脚本、管道、重定向或机器输出。仅在可信项目中开启。

**常见运维和 CI 查询**也能使用这三个宿主的自动压缩。按子命令及参数匹配，不按工具名整体放行。[完整示例与边界](../../compact-hooks.md#operations-and-ci)。

| 场景 | 支持的示例 |
| --- | --- |
| 容器 | `docker compose ps`、`docker stats --no-stream`、`podman logs --tail 100 api` |
| 集群 | `kubectl get pods -A -o wide`、`kubectl top nodes`、`kubectl logs deployment/api --tail=100`、`helm list -A` |
| 服务与日志 | `systemctl --no-pager status api.service`、`journalctl -u api -n 80 --no-pager`、`tail -n 100 app.log` |
| 主机资源 | `df -h /`、`du -sh build`、`free -h`、`tasklist /svc` |
| 流水线 | `gh run list --limit 10`、`gh pr checks 42`、`glab ci list`、`aws codebuild list-builds --output table --no-cli-pager` |
| 基础设施 | `terraform validate`、`tofu fmt -check`、`ansible-playbook --syntax-check site.yml`、`shellcheck scripts/build.sh` |

表格保留每行，缩短列间空白；连续重复的普通日志保留首尾和省略数量。容器日志、`kubectl logs`、`journalctl`、`head` 和 `tail` 要求明确指定 1–10,000 行。持续追踪、部署、删除、重启、凭据读取及 JSON/YAML 输出不自动改写，不等于禁止宿主执行。

匹配到的运维命令和清单表格默认只记统计，不生成原文恢复 ID。显式设置 `KEEL_COMPACT_STORAGE=full` 才会明文保留原文，`off` 禁用记录。屏幕和 Agent 仍能看到输出，请勿把含有敏感信息的日志交给 Agent。

`init` 与 `update` 都不会安装 Hook。可先运行 `keel hook install --target codex --dry-run --json` 预览，去掉 `--dry-run` 才会写入。宿主需要能通过 PATH 找到 `keel`。

```sh
keel hook install --target <host|all> [--global] [--dry-run]
keel hook status [--target <host|all>] [--global]
keel hook uninstall --target <host|all> [--global] [--dry-run]
keel hook emit --host <host>
```

| 宿主 | 配置文件 | 事件 | 上下文字段 |
| --- | --- | --- | --- |
| `claude` | `.claude/settings.json` | `UserPromptSubmit` | `hookSpecificOutput.additionalContext` |
| `codex` | `.codex/hooks.json` | `UserPromptSubmit` | `hookSpecificOutput.additionalContext` |
| `gemini` | `.gemini/settings.json` | `BeforeAgent` | `hookSpecificOutput.additionalContext` |
| `antigravity`（`agy`） | `.agents/hooks.json`；全局为 `~/.gemini/config/hooks.json` | `SessionStart` | `injectSteps` |
| `cursor` | `.cursor/hooks.json` | `sessionStart` | `additional_context` |

在 Codex 中打开 `/hooks`，核对并信任这条命令。`keel hook status` 只检查注册状态。返回的 `hookSpecificOutput.hookEventName` 为 `UserPromptSubmit`，供宿主把提醒加入当前轮次。参见 [Codex Hook 文档](https://developers.openai.com/codex/hooks/)。

默认相对于有仓库标记的根目录操作。只有加上 `--global` 才会改用用户主目录。安装和卸载拒绝符号链接，保留其他配置和 Hook，JSON 排版可能变化。`all` 表示全部五家。`status` 默认检查全部，返回文件、命令及生效粒度。Cursor 和 Antigravity 只在会话开始时注入，其他三家每轮生效。

宿主直接调用 `emit`，无需额外脚本。它优先使用标准输入中非空的 `cwd`，其次取 `workspace_roots` 中第一个非空路径（Cursor）或 `workspacePaths`（Antigravity），最后回退到工作目录。它只补充上下文，不拦截工具。即使输入损坏或 Git 出错也以 0 退出。没有 `.keel/config.yaml` 时跳过任务与 Git 检查。

以下为 `.keel/config.yaml` 的可选默认值，可在 `.keel/config.local.yaml` 逐字段覆盖。

```yaml
hooks:
  reminder: true
  repoSignals: true
  gitTimeoutMs: 200
```

`reminder` 控制沟通提示。`repoSignals` 按任务 ID 倒序列出最近两个仍有未决问题的开放任务及问题数，用 `+N more` 标明其余任务数，省略问题原文。变更命中的 invariant 规则 ID 最多列出五条。

`gitTimeoutMs` 是 Git 超时毫秒数，设为 0 可跳过 Git。超时后会结束 Git 进程组，保留其余提示。最终没有提醒内容时，五家宿主都收到 `{}`。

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

`match` 和 `context` 只返回生效规则，省略 `status` 表示生效。旧决策可设置 `status: superseded` 和 `supersededBy: new-rule-id`，指向仍生效的规则。`verifiedBy: [test]` 声明对应的本仓检查项，不能代替本次验证。可选的 `reviewedAt: YYYY-MM-DD` 超过 365 天后提醒复核。

把 `paths` 写成 `path` 等未知字段会导致校验和匹配报错。`--stale` 还检查空白、占位和重复正文。新建规则时可用 `--body "原因…"` 写明依据。`index` 是保留名称；已有带 frontmatter 的同名规则不会被模板更新覆盖。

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

`create` 用当天日期生成 ID。归一化后的 slug 若已有日期前缀，先剥离，再把正文截到 48 字符；只有日期则回退为 `task`。`done` 返回 `distillHint`，提示如何把本次经验整理成检查项或规则，有交集时附上最多三个 Git 热点路径。归档任务位于 `.keel/tasks/archive/<id>/`，可用 `keel task show archive/<id>` 读取。

`link` 和 `unlink` 都需要至少一个 `--repo`。关联时验证仓库、遵守 MCP 的锁定根，并按规范仓库路径去重。解除关联可按已保存的别名或匹配路径执行，即使本机已没有该检出。二者只更新 `meta.json`，不改用户编辑的 `spec.md`。

任务 ID 保留中文等 Unicode 字母和数字，并避开已归档的 ID。`keel task reopen archive/<id>` 将任务移回活动目录。状态更新保留额外元数据。在 `spec.md` 中可这样记录交接：

```md
## 待决问题

- [ ] 哪些客户端版本需要兼容旧格式？
- [x] 保留现有端点

## 验收标准
- [ ] 接口检查 [gate:producer]
- [ ] SDK 兼容 [gate:sdk:contract]
- [x] 在工单 42 确认示例
- [ ] 实测已安装的客户端

## 交接
等待 Windows 测试机。
```

`## 待决问题` 或 `## Open Questions` 下的 `- [ ]`、`- [x]`、`- [X]` 会被解析，普通列表项和代码围栏里的示例会跳过。有问题时，`task show` 与 `context --task` 会在 `openQuestions` 中返回 `text` 和 `resolved`。未勾选的条目会让 `done` 返回 `openQuestionsHint`，不阻止完成，也不会把提示写进元数据。

也支持 `## Acceptance Criteria` 和 `## Handoff`。`verify --task <id>` 逐项显示本次结果。标记了检查项（`[gate:...]`）时以实际执行结果为准，没有仓库前缀表示本仓；未勾选的人工项是 `pending`。加 `--record` 将最近一次结果和时间写入任务目录的 `keel-verification.json`，不保存命令输出或环境变量。`task show` 和 `context --task` 分开展示当前清单与 `lastVerification`。历史结果不能替代本次验证。`task done` 用于改变状态并提示待核对事项，不代表验收通过。

## `keel verify`

```sh
keel verify [--compact | --full | --failures-only] [--plan | --record] [-g | --gate <name...>] [--git] [--staged] [--base <ref>] [--fail-fast] [-j | --jobs <N|auto>] [--linked] [--repo <name|path>]... [--task <id>]
```

指定[输出模式](../../compact-verify.md)后，每个已启动的检查项计量一次。`--full` 保留原有尾部限制，`--compact` 在截断前提取关键信息，`--failures-only` 还会省略常规成功信息。不指定时沿用原有输出，不写入 Compact。仅成功缓存的检查项返回 `outputId`。

以有界并发运行选中的检查。命令行 `-j, --jobs <N|auto>` 优先于 `.keel/config.yaml` 中的 `verify.jobs`。默认 `auto` 取可用 CPU 数和选中检查项数的较小值；`--jobs 1` 恢复串行。

`serial: true` 让单个检查项按配置顺序独占执行；同一 `group` 的检查项在一次验证内不会重叠。`--fail-fast` 在发现失败后停止启动新检查，并取消当前仍运行的其他检查进程组。取消项标记为 `cancelled: true`、`passed: false`。

结果仍按配置顺序排列，并报告 `jobs`、`wallMs` 和每项的 `startedAtMs`。原有 `paths` 增量筛选（`--git` / `--staged` / `--base`）、单检查超时 `timeoutMs`（默认 120s，结束该进程组并返回 `exitCode: 124`）以及 `maxOutputChars`（默认 16,000，保留日志末尾）仍适用。

`env` 为单个检查项注入字符串环境变量；键不能为空，且不得含 `=` 或 NUL。`os` 可列 `windows`、`macos`、`linux` 或 `unix`（匹配 macOS 和 Linux）。平台不匹配的检查项列到 `skipped`，不算失败。

### 判断实际验证范围

`keel verify --git --plan` 仅预览选中的检查项、命中文件、跳过原因和缺口，不实际执行。预览返回 `ready`、`plannedCoverage`，不返回 `passed`。去掉 `--plan` 才执行。

- `passed` 反映执行结果和必跑检查；另看 `executed`、`coverage`（`none`、`partial`、`complete`）和 `gaps`。没有适用检查项也可能退出成功。跳过可选仓库或不适用的平台会影响覆盖情况。
- `uncovered` 列出没有命中已选本仓专项检查的路径。全局检查仍会执行；这不是代码测试覆盖率。
- `--staged` 按暂存路径筛选，命令实际读取**工作区**，报告含 `staged_filter_only`。`--base X` 取 `X...HEAD` 加未暂存的已跟踪差异。显式 `--gate` 优先于 Git 筛选，不自动扩展到其他仓库。
- 检查项的 `required: true` 优先于路径筛选，遗漏该检查或平台不匹配会失败。常规验证会自动加入必需仓库，且它必须至少执行一项检查。详见[跨仓契约](./architecture#contracts)。

## `keel hotspots`

```sh
keel hotspots [--commits <n>] [--limit <n>]
```

按近期提交频率与 bugfix/revert 次数对现存文件排名（`score = fixTouches * 3 + touches`），嵌套 monorepo 下同样精准对齐路径。

## `keel mem`

```sh
keel mem sources [--source <name>]
keel mem sessions [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--no-worktrees]
keel mem search <query> [--intent current|history] [--source <name>] [--scope project|linked|all] [--repo <name|path>]... [-n | --limit <count>] [--exclude-session <ID>]... [--include-active] [--since <date|duration>] [--role <user|assistant|artifact>] [--per-session <N>] [--no-worktrees]
keel mem show <sessionId> [--limit <count> | --around <turn> [--before <N>] [--after <N>]]
```

合法来源为 `keel`（任务和规则）、`claude`、`codex`、`opencode`、`antigravity`、`gemini` 和 `custom`。其他非空值会报错。

跨仓 `keel` 和 `custom` 结果携带所属仓库的 `root`。用 `keel -C <root> mem show <sessionId>` 继续读取，仓库外的自定义记忆目录和临时 `--repo` 选择也适用。

每个会话只返回得分最高的一条；默认 `--scope all` 会统一给本仓库命中加权，包括 Keel 与自定义文档。检索跳过搜索命令的回显，并按 `KEEL_MEM_EXCLUDE_SESSION`、`CLAUDE_SESSION_ID`、`CODEX_THREAD_ID` 自动排除会话。`--exclude-session <ID>` 可重复使用，支持完整 ID、ID 后缀或 transcript 文件名 stem 的一部分；`--include-active` 只关闭自动排除。`show` 仍读取原始轮次。

`mem search` 和 `mem sessions` 默认将 Git 兄弟 worktree 计入 transcript 归属，适用于 `project`、`linked` 及 `all` 中的项目加权；不会重复扫描兄弟 worktree 的 Keel 规则和任务。用 `--no-worktrees`（MCP `includeWorktrees: false`）关闭；MCP 启用 `--lock-root` 时，锁定根外的 worktree 不纳入。

需要现行约束时，`keel mem search "MCP root" --source keel --intent current` 优先显示生效规则，已被替代的排在最后；默认 `history` 保留相关性排序。用 `knowledge` 区分规则与任务历史。命中结果的 `turn` 从 1 开始，`keel mem show <sessionId> --around 45` 读取第 45 轮和前后各最多 3 轮。`--before`、`--after` 可设为 0，`startTurn` 是返回的首轮编号。不指定 `--around` 时默认读取前 30 轮。

## `keel context`

```sh
keel context [--paths <files...>] [--task <id>] [--git | --staged | --base <ref>] [--linked] [--repo <name|path>]... [--no-body] [--sessions <N>] [--hotspots <N>]
```

只读开局摘要包括 `openTasks`、`changedFiles`、`matchedRules`、`recentSessions`、`hotspots`，以及 `root` / `rootFallback` 和关联仓的跳过信息或警告。默认取工作树变更并带规则正文；`--no-body` 只返回摘要。最近会话和热点默认各 5 条，热点只属于本仓。联动时 `changedFiles` 以 `{root, files}` 分组，`matchedRules` 与 `rules match` 同形。有仓库标记但不在 Git 工作树内，Git 结果为空。无仓库标记时按只读回退返回 `rootFallback: true` 和空集合，不扫描 transcript。

`keel context --paths src/model.rs --task <id>` 把计划修改的文件纳入规则匹配和检查建议，单独保留真实 Git 变更。热点优先显示计划文件；重复修复时会列出相关规则与检查项。规则重叠只提示人工复核，不推断语义冲突。开放任务的元数据超过 14 天未更新时会提示确认状态。

## `keel migrate`

```sh
keel migrate scan
keel migrate plan
keel migrate cleanup [--dry-run] [--state-dir <dir>]
keel migrate rollback [--dry-run] [--force] [--state-dir <dir>]
```

扫描并安全清理冲突的旧框架配置（完整覆盖 Trellis 的 `.trellis/`、`AGENTS.md`、`CLAUDE.md`、`.agents/skills/trellis-*`、`.claude/`、`.codex/`、`.cursor/`、`.gemini/`，以及 `.cursorrules`、Windsurf、Spec-Kit、BMAD），外部 SHA-256 备份保护、支持无损回滚。迁移会保留配置文件中已有的 Keel 提醒。

## `keel ablate` 与 `keel restore`

```sh
keel ablate [--dry-run] [--state-dir <dir>]
keel ablate status [--state-dir <dir>]
keel restore [--dry-run] [--force] [--state-dir <dir>]
```

将 Keel 相关文件临时移入外部 SHA-256 校验快照以做 A/B 对比，随后逐字节恢复。`AGENTS.md` 和 `CLAUDE.md` 只剥离 Keel 块，剥离后为空才删除文件。 仓库级 Hook 配置纳入同一快照，仅剥离 Keel 条目。恢复前检查所有路径的冲突，全局注册保持原样。

## `keel mcp`

```sh
keel mcp [--root <path>] [--lock-root] [--memory-scope project|linked|all]
```

启动内置 stdio JSON-RPC 2.0 MCP 服务，暴露全部 17 个工具。

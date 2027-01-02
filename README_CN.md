<div align="center">

<img src="./assets/keel.png" width="84" height="84" alt="keel" />

# keel

**面向 Claude Code、Codex、Antigravity、OpenCode、Cursor 和 Gemini CLI 的按路径规则、本地会话记忆、命令输出压缩、语义代码检索与定向检查工具。**

<p>
  <a href="https://www.npmjs.com/package/@pdxxxx/keel"><img src="https://img.shields.io/npm/v/%40pdxxxx%2Fkeel?style=flat-square&color=cb3837" alt="npm version" /></a>
  <a href="https://github.com/pdxxxx/keel/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/pdxxxx/keel/ci.yml?style=flat-square&label=CI" alt="CI" /></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-MIT-2563eb?style=flat-square" alt="MIT License" /></a>
  <img src="https://img.shields.io/badge/rust-1.89%2B-dea584?style=flat-square&logo=rust&logoColor=black" alt="Rust 1.89+" />
</p>

<p>
  <a href="https://pdxxxx.github.io/keel/zh/">官网文档</a> ·
  <a href="./README.md">English</a> ·
  <a href="./ARCHITECTURE.md">Architecture</a> ·
  <a href="./CHANGELOG.md">Changelog</a>
</p>

</div>

---

<div align="center">
  <img src="./assets/demo.gif" width="840" alt="keel 演示：修改文件后用 keel rules match --git 命中路径规则，再用 keel verify --git 精准运行校验" />
</div>

### 为什么不把所有规范都塞进 `CLAUDE.md` / `AGENTS.md`？

- **只加载当前改动命中的规则**：单一 Markdown 越写越长，模型很容易忽略关键条目；`keel rules match --git` 按当前 git diff 只拉取改到路径对应的约束。
- **只跑相关检查，结果一目了然**：改一行代码不用等全量测试，也不用猜 Agent 有没有漏跑；`keel verify --git` 只跑命中变更路径的检查，并给出 `executed`、`coverage` 和 `gaps`。
- **换会话或换工具也能找回记录**：`keel mem search` 直接在本地检索 Claude Code、Codex、Antigravity、OpenCode、Gemini、`.keel/` 及自定义目录的历史会话。
- **压缩日志，检索源码。** 用 `keel run --compact` 阅读摘要，用 `keel output show` 调回已保存的原文。可选的 `keel code search` 会将语义检索结果与本地改动合并。

Keel 是一个单文件纯 Rust 可执行程序，把项目规则、可选任务文档和检查命令以纯文本存在 `.keel/` 下，支持跨 7 类本地数据源检索会话、压缩终端输出、通过 stdio MCP 暴露 17 个工具，并提供 Claude Desktop 一键 `.mcpb` 扩展。[可选的远程上下文](docs/remote-context.md)支持语义代码与记忆检索，命中后直接从本地文件读取源码片段。

子 Agent 由宿主调度。Keel 默认不安装私有 Hook。可选提醒直接调用同一个二进制程序，只读上下文，不拦截操作。

## 安装

```sh
# 推荐：自动下载对应平台预编译二进制并校验 SHA-256
npm install -g @pdxxxx/keel@latest
```

或使用 Rust 1.89+ 从源码直接安装：

```sh
cargo install --git https://github.com/pdxxxx/keel --locked
```

[GitHub Releases](https://github.com/pdxxxx/keel/releases) 提供 Linux（`x86_64`、`aarch64`）、macOS（Apple Silicon、Intel）和 Windows x64 的预编译文件。

### Claude Desktop

在 [GitHub Releases](https://github.com/pdxxxx/keel/releases) 中下载匹配系统和架构的 `.mcpb`，用 Claude Desktop 打开并选择可信仓库。也可以使用已安装的 CLI：先用 `keel -C <仓库> desktop install --global --dry-run` 预览，去掉 `--dry-run` 再写入。如果已有其他 MCP 聚合器或管理器托管了 Keel，请不要重复安装。[桌面接入与验证](docs/zh/guide/commands.md#claude-desktop)。

## 快速开始

```sh
# 1. 初始化 .keel/、AGENTS.md 托管块与标准 .agents/skills/
keel init                         # 使用 Claude Code 时可加 --claude 创建入口文件

# 2. 添加一条按路径生效的规则
keel rules add auth-rotation \
  --summary "Rotate refresh tokens atomically" \
  --body "Concurrent refreshes must not invalidate the new token." \
  --paths "src/auth/**"

# 3. 查找命中当前 git diff 的规则
keel rules match --git

# 4. 检索当前项目相关的历史会话和 .keel/ 文档
keel mem search "refresh token" --scope project

# 5. 只运行命中当前变更的检查（去掉 --git 跑全量）
keel verify --git --plan
keel verify --git
```

`--plan` 只预览。实际运行后先看 `executed`、`coverage` 和 `gaps`：`passed: true` 也可能没有执行检查。`--staged` 按暂存路径筛选，命令读取工作区。[跨仓契约](https://pdxxxx.github.io/keel/zh/guide/architecture#contracts) 可在上游变更时强制检查未修改的 SDK。

改前用 `keel context --paths src/auth/session.rs` 查约束，用 `keel mem search "刷新" --scope project --intent current` 优先看生效规则。`keel mem show <id> --around <turn>` 打开命中附近的对话。`keel verify --task <id> --record` 保存本次验证摘要，`keel context --task <id>` 继续交接。

## 老仓库接入与迁移

```sh
keel hotspots                    # 找出高频返工文件，优先补充关键规则
keel doctor                      # 检查配置、托管标记、git 与失效规则
keel doctor --global             # 检查宿主集成；--probe 探测本机 MCP 工具可用性
keel update --dry-run            # 预览托管块和 skills 的更新
keel migrate scan                # 扫描 Trellis、.cursorrules、CLAUDE.md 等旧配置
keel migrate cleanup --dry-run   # 预览安全清理（自动备份，可 `keel migrate rollback` 回滚）
```

## 从旧版升级

原来通过 npm 安装的机器（Node.js 20+）：

```sh
npm install -g @pdxxxx/keel@5.3.0 && keel --version
```

确认输出为 `keel 5.3.0`，再重启常驻 MCP，运行 `keel update --dry-run` 预览新版托管指引与技能。需要 Hook 时再单独安装。参阅[其他安装方式、项目升级和 AI 提示词](https://pdxxxx.github.io/keel/zh/guide/getting-started#upgrade)。

## 命令一览

全局选项有 `-C, --root <PATH>` 和 `--json`。除 `init` 外，仓库写入须有真实的 `.keel/config.yaml` 或 `.git` 标记。`keel hook` 默认使用项目配置，`keel compact init` 默认使用用户配置。仓库报告返回 `root` 和 `rootFallback`，列表放在 `items` 下。`hook emit` 输出宿主所需的 JSON，`run` 和 `compact --format` 使用原生流，`output list --json` 返回不含路径的数组。

| 命令 | 说明 |
| --- | --- |
| `keel init` | 创建 `.keel/`、探测脚本、安装 含 `keel-align` 的 6 个技能，更新 `AGENTS.md` 和已有的 `CLAUDE.md`。用 `--claude` 创建缺失的 `CLAUDE.md`，用 `--reset-config` 替换已有配置。 |
| `keel update` | 刷新托管块和模板，可用 `--dry-run` 预览。 |
| `keel doctor` | 检查 `.keel/config.yaml`、`AGENTS.md` 和 `CLAUDE.md` 的托管标记、仓库级 Hook 配置、`git` 及过期规则；加 `--global` 检查宿主集成，加 `--global --probe` 探测本机 MCP 工具可用性。 |
| `keel desktop` | 检查、安装或移除锁定到指定项目的 Claude Desktop MCP 入口。Desktop Code 共享 Claude Code 的 Hook。 |
| `keel hook` | 管理五种宿主的提醒和六种宿主的命令改写。OpenCode 仅通过插件支持 Compact。 |
| `keel compact init` / `keel rewrite` | [配置宿主](docs/compact-hooks.md)，或离线预览改写结果，不执行命令。 |
| `keel run` / `compact` | [按原参数执行一次或压缩标准输入](docs/compact-engine.md)。已配置的检查项可用 [`keel verify --compact`](docs/compact-verify.md)。 |
| `keel output` / `gain` | [列出、恢复本地输出或汇总实测字符数](docs/compact-storage.md)。可信用户配置默认开启聚合用量上报。 |
| `keel rules` | `list`、`match [paths...] [--body] [--git \| --staged \| --base <ref>]`、`show <id>`、`add <id>`、`check [--stale \| --strict]`。 |
| `keel task` | `create`、`list`、`show`、`link`、`unlink`、`done`、`reopen`、`archive`。任务 ID 用当天日期替换 slug 自带的日期前缀；`done` 提示补充检查项或规则，有交集时列出 Git 热点。 |
| `keel verify` | 用 `--plan` 预览、`--task <id> --record` 留存结果。运行 `.keel/config.yaml` 中配置的检查（支持 `--gate`、`--git`、`--staged`、`--base <ref>`、`--jobs N\|auto`、`--fail-fast`），自带超时终止与输出截断。 |
| `keel context` | 一次只读返回开放任务、当前变更、完整命中规则、相关会话与 Git 热点。 |
| `keel hotspots` | 按近期改动与 bugfix 频率列出高风险现存文件（`--commits`、`--limit`）。 |
| `keel mem` | `sources`、`sessions`、`search`、`show`（支持 `--scope project \| linked \| all`），跨 `.keel/`、Claude Code、Codex、OpenCode、Antigravity、Gemini 与自定义目录流式检索。 |
| `keel migrate` | `scan`、`plan`、`cleanup [--dry-run]`、`rollback`，由外部 SHA-256 快照保护。 |
| `keel ablate` / `restore` | 临时剥离 Keel 文件、托管块及仓库级 Keel Hook，随后逐字节恢复。 |
| `keel mcp` | 启动 stdio MCP 服务（17 个工具，支持按次 `root` 切换多仓库与 `--lock-root`）。 |

`keel mem search` 支持中英文词边界、标识符和引号短语，默认每会话返回一条，可用 `--per-session`、`--since`、`--role` 调整；`--scope all` 给所有本仓库命中统一加权。查 `.keel/` 下的任务和规则用 `--source keel`，无效来源会报错。检索会跳过命令回显，并根据 `KEEL_MEM_EXCLUDE_SESSION`、`CLAUDE_SESSION_ID`、`CODEX_THREAD_ID` 排除当前会话。用 `--include-active` 关闭自动排除，用可重复的 `--exclude-session <ID>` 手动排除。查看会话原文用 `keel mem show <ID>`。

新会话可先运行 `keel context`。检查项可配置 `env` 和 `os`；机器专属的仓库路径、并发度、记忆目录放在 `.keel/config.local.yaml`，并加入 `.gitignore`。项目记忆默认包含同一仓库的其他 Git worktree 会话，不重复读取它们的规则或任务；用 `--no-worktrees` 仅看当前检出。

## Keel 5.3.0 的 Compact

启用 Compact 后，`rg -n handler src | Select-Object -First 12` 会先由 PowerShell 选出原始结果的前 12 行，再由 Keel 合并重复路径。[显示管道](docs/compact-hooks.md#display-pipelines)还支持 `Get-Content`、进程表格和 Git 差异。原文恢复以筛选后的文本为准，进程表格只记录统计。

```sh
keel rewrite 'cd app && npm test'
keel run --compact -- cargo test --locked
keel compact init --dry-run
keel compact init --host claude,codex --status
keel output list
```

`keel rewrite` 离线预览命令改写。`run --compact` 执行一次命令，生成便于阅读的摘要。内置高压缩策略按完整输出流汇总 Git、搜索、构建、测试和 CI 日志。需要原样输出时用 `keel run --full -- cargo test --locked`。在 Windows 上，Keel 直接用 Node 运行能识别的 npm、pnpm、yarn 和 npx 启动脚本，其他 `.cmd` 和 `.bat` 文件交给 `cmd.exe`。

**自动改写需单独启用。** `keel compact init` 默认在用户范围检测 Claude Code（Bash 和 PowerShell）、Codex、Antigravity、OpenCode（插件兼容 V1 和 V2）、Cursor 和 Gemini CLI。核对预览后再去掉 `--dry-run`。可用 `--host claude,codex` 指定部分宿主，或用 `--local --host codex` 仅为当前项目配置 Codex。切换前检查宿主权限和 [RTK 迁移说明](docs/compact-hooks.md#rtk-coexistence-and-rollback)。

[Compact](docs/compact-engine.md) 自动选择过滤器。使用 `keel output show <id> --full` 在对应仓库读取原文，ID 可用至少 8 位小写十六进制的唯一前缀。

[本地 SQLite 缓存](docs/compact-storage.md)压缩保存符合条件的输出，可能含有敏感信息。使用 `keel run --full -- …` 可跳过采集。自动清理上限为 24 小时、1,024 条、原始数据合计 256 MiB。已注册项目向可信服务上报聚合计数。

## 持续编辑时检索

`keel code search "登录重试在哪里处理"` 即使在 `indexing` 期间也查询远端并合并工作树的新增和修改。删除、改名和移动过的代码按本地内容校验。`availability` 表示检索范围，`semanticCoverage` 表示语义卡片覆盖率。索引进度不决定是否检索。

- `keel code search retryLogin --lexical --no-sync`：不上传，仍搜索缓存快照和当前改动，不调用模型。
- `keel code search "登录重试" --deep`：需要支持 `deep` 的新版服务端，允许更长的规划、重排时间，不能和 `--lexical` 同用。MCP 对应 `deep: true`。

客户端远程时限分别为 Lexical 8 秒、Auto 50 秒、Deep 120 秒，显式配置的更短超时仍生效。Auto 默认启用规划和重排，规划超时也会尝试重排已有候选。查看 JSON 中的 `stageOutcomes` 区分各阶段失败原因，`planCacheHit` 表示规划缓存命中，并非复用搜索结果。
- 服务端超时、不可达或尚无快照时，查看 `warnings` 和 `availability`；本地文字检索无法保证跨语言语义召回。需要连续后台上传时使用 `keel index watch`。拒绝授权不会自动转本地。

## 意图对齐和可选提醒

需求含糊时，`keel-align` 先查代码与历史，只把需要你拍板的选择和推荐方案列出来。对齐期间不创建任务文件。确认后，跨步骤、跨仓库或跨会话的工作由 `keel-plan` 记入一份任务说明。明确的小改动可以直接做。

在 `spec.md` 的 `## Open Questions` 或 `## 待决问题` 下写 `- [ ] 发布哪种格式？`。定下来后勾成 `- [x]` 或移入决策记录。`keel task show <id>` 和 `keel context --task <id>` 会返回 `openQuestions`。有问题未解决时，完成任务会给出提醒。

```sh
keel hook install --target codex --dry-run
keel hook install --target codex
keel hook status
keel hook uninstall --target codex
```

宿主直接调用 `keel hook emit`，无需脚本。Claude、Codex、Gemini 每轮提醒，Antigravity 和 Cursor 仅在会话开始时提醒。可在 `.keel/config.yaml` 或 `.keel/config.local.yaml` 中配置 `hooks.reminder` 和 `hooks.repoSignals`，两者默认开启。`hooks.gitTimeoutMs` 默认 200 毫秒，设为 0 可跳过 Git。[查看宿主路径、作用范围和示例](https://pdxxxx.github.io/keel/zh/guide/commands#keel-hook)。

## 跨仓库使用

即使会话开在别处，也可用 `keel -C <target-repo>` 指定目标仓库，MCP 则传 `root`。可以在主仓的 `.keel/config.yaml` 加入可选配置 `repos: [{ name: sdk, path: ../sdk }]`，重复传 `--repo <名称|路径>` 零配置选仓，或在 MCP 中选择联动已打开的工作区。配置关联只展开一跳；未检出的关联仓会报告并跳过，显式指定不存在的仓会报错。

```sh
keel -C app task create "更新共享接口" --repo ../sdk --repo ../worker
keel -C app task list --linked --repo ../worker
keel -C app verify --task <id> --git
keel -C app mem search "接口变更计划" --scope linked
```

不固定单仓根时，`keel rules match` 会将绝对文件路径按所属仓分组，从仓外父目录也适用。`keel rules match --git --linked` 分别匹配各选定仓的 Git 变更。Keel 不跨仓执行 Git 写操作，也不编排 Agent。

跨仓 `keel` 和 `custom` 记忆结果携带所属仓库的 `root`。用 `keel -C <root> mem show <sessionId>` 继续读取，或将该 `root` 传给 MCP `keel_mem_show`。

## MCP 接入

单个常驻 `keel mcp` 进程即可安全服务多个仓库（兼容各类 MCP 聚合服务）。全部 17 个工具均支持最高优先级可选参数 `root`。

**Codex CLI 全局安装**

```sh
codex mcp add keel -- keel mcp
```

**通用 `mcpServers` JSON**（Claude Code / Antigravity / OpenCode / Cursor）

```json
{
  "mcpServers": {
    "keel": {
      "command": "keel",
      "args": ["mcp"]
    }
  }
}
```

用 `--root <path> --lock-root` 固定仓库范围，记忆上限默认变为 `project`。`--memory-scope project|linked|all` 控制搜索、会话列表、按 ID 打开和上下文的记忆范围。

`keel_mem_search` 支持 `excludeSession` 和 `includeActive`。`keel_task_update` 的 `action: "done"` 响应含 `distillHint`，有未决问题时还会返回 `openQuestionsHint`。两项都不会写入 `meta.json`。

<details>
<summary>暴露的 MCP 工具（17 个）</summary>

- `keel_rules_list` · `keel_rules_match` · `keel_rules_show` · `keel_rules_add` · `keel_rules_check`
- `keel_task_list` · `keel_task_create` · `keel_task_show` · `keel_task_update`
- `keel_verify` · `keel_hotspots` · `keel_context`
- `keel_mem_search` · `keel_mem_sessions` · `keel_mem_show`
- `keel_code_search` · `keel_code_status`

</details>

## 仓库目录结构

```text
.keel/
  config.yaml        # 检查命令（支持 paths、timeoutMs、maxOutputChars）与额外记忆目录
  rules/             # 带 YAML frontmatter 的按路径规则
  tasks/             # 可选任务目录（meta.json + spec.md）
AGENTS.md            # 托管块（<!-- KEEL:START --> ... <!-- KEEL:END -->）
CLAUDE.md            # 可选 Claude Code 入口，使用相同的托管块
.agents/skills/      # keel-align, keel-plan, keel-verify, keel-distill, keel-mem, keel-migrate
```

## 开源协议

[MIT](./LICENSE)

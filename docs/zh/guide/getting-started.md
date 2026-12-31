# 安装与起步

## 安装

通过 npm 一行安装（自动下载当前平台预编译 Rust 二进制并强制校验 SHA-256）：

```sh
npm install -g @pdxxxx/keel@latest
```

或使用 Rust 1.89+ 从源码直接安装：

```sh
cargo install --git https://github.com/pdxxxx/keel --locked
```

[GitHub Releases](https://github.com/pdxxxx/keel/releases) 提供 Linux（`x86_64`、`aarch64`）、macOS（Apple Silicon、Intel）和 Windows x64 的预编译文件。

验证安装：

```sh
keel --version
```

## 初始化仓库

在项目根目录执行：

```sh
keel init
```

这会创建纯文本、Git 友好的目录结构：

```text
.keel/
  config.yaml        # 自动探测的检查命令（typecheck / lint / test）与记忆源
  rules/
    index.md         # 规则格式说明
  tasks/             # 可选的单文档任务目录
AGENTS.md            # 托管块（<!-- KEEL:START --> ... <!-- KEEL:END -->）
.agents/skills/      # keel-align, keel-plan, keel-verify, keel-distill, keel-mem, keel-migrate
```

`keel init` 完整保留 `AGENTS.md` 托管块之外的用户正文，并且除非显式传入 `--reset-config`，绝不会覆盖已有的 `.keel/config.yaml`。

使用 Claude Code 时，可用 `keel init --claude` 创建它读取的 `CLAUDE.md`。如果文件已存在，直接运行 `keel init` 就会加上托管块并保留原有正文。

### 交给 AI 一键初始化（新项目）

```text
请使用本机已安装的 `keel`（先确认 `keel --version` 为 5.0.0）为当前项目初始化 Keel。全程自主完成，不要执行 `git commit` 或 `git push`：

1. 执行 `keel init`。
2. 核查 `.keel/config.yaml`：对照项目构建脚本与 CI 配置补全真实有效的 `verify.gates`（Monorepo 为模块检查项加上 `paths`）。如果是刚建好的空白仓库，保持 `verify.gates: []`，不要编造假命令。如有长期文档目录（如 `docs/adr`），加入 `memory.sources`。
3. 规则宁缺毋滥：不要写通用风格规范或目录说明；能跑命令自动检查的都进 `verify.gates`；只用 `keel rules add --paths` 记录读附近代码猜不出来的隐蔽坑、明确禁令或外部怪癖（每条 10–20 行）。新项目保持 0 条自定义规则完全合理。
4. 执行 `keel doctor`、`keel rules check --strict`，若已配置检查项则执行 `keel verify`。
5. 简要汇报初始化的文件、检查项列表、新增规则及验收结果。
```

### 跨多个仓库协作

从本仓出发，无需先改配置。把示例路径换成实际检出的仓库：

```sh
keel rules match /work/app/src/client.rs /work/shared-sdk/src/lib.rs /ops/services/deploy.yml
keel task create "更新共享接口" --repo ../shared-sdk --repo /ops/services
# 把下面的 ID 换成 task create 返回的 ID
keel verify --task 2026-12-07-update-shared-interface --git
keel mem search "共享接口" --scope linked --repo ../shared-sdk --repo /ops/services
```

常用关联可写到 `.keel/config.yaml` 的顶层 `repos`（见[架构与配置](./architecture)），再用 `keel verify --linked` 或 `keel task list --linked`。本机缺少的已配置关联会报告并跳过，不妨碍部分检出。IDE 也可通过 MCP 直接提供多个工作区，不必改配置。

## 先体验 Compact，无需安装 Hook

```sh
keel rewrite 'cd app && npm test'
keel run --compact -- git status
keel output list
```

`keel rewrite` 只离线预览改写结果，不执行命令。`run --compact` 执行一次命令。Keel 5.0.0 默认用 `compact` 档位生成适合阅读的摘要，需要原样输出时用 `keel run --full -- git status`。Windows 支持 `.cmd` 和 `.bat`，能识别的 npm、pnpm、yarn、npx 启动脚本由 Node 直接运行，其余批处理交给 `cmd.exe`。

**敏感操作前先检查存储设置。** 符合条件的原文默认在本地明文保存，可能含有敏感信息。将 `KEEL_COMPACT_STORAGE` 设为 `counts` 仅保留统计，或设为 `off` 禁用存储。要[恢复已保存的输出](../../compact-storage.md)，从 `keel output list` 复制至少 8 位小写十六进制的唯一前缀，代入 `keel output show <id> --full`。共享 LRU 缓存默认上限为 256 MiB。若原文已保存且输出被截断或命令失败，标准错误中会提示短 ID。

### 开启自动改写

```sh
keel compact init --dry-run
keel compact init --host claude,codex --dry-run
keel compact init --local --host cursor --dry-run
```

`keel compact init` 默认检测用户范围内的宿主。选择一种方式预览，核对后去掉 `--dry-run` 再执行即可安装。支持 Claude Code（Bash 和 PowerShell）、Codex、Antigravity、OpenCode（插件兼容 V1 和 V2）、Cursor 和 Gemini CLI。`--local` 未指定 `--host` 时会在仓库中选择全部六种宿主。使用同一范围和宿主列表，加 `--status` 检查或加 `--uninstall` 卸载。切换前[检查宿主权限和 RTK 冲突](../../compact-hooks.md)。`keel init` 和 `keel update` 都不会安装 Hook。

无需创建配置文件。可在 `~/.config/keel/compact.toml` 中[设置档位和自定义过滤器](../../compact-profiles.md)，在项目的 `.keel/compact.toml` 中逐项覆盖。升级后若想沿用旧版分块显示，可设置 `profile = "balanced"`。

## 升级到 Keel 5.0.0 {#upgrade}

### 每台机器：沿用原安装方式

先用 `keel --version` 看版本。Windows 用 `Get-Command keel -All`，macOS / Linux 用 `type -a keel` 检查实际路径。选择下面一种命令，避免 npm 和 Cargo 同时安装导致旧版本遮挡新版。

**npm（Node.js 20+）**，在 PowerShell 7、Bash 或 zsh 执行：

```sh
npm install -g @pdxxxx/keel@5.0.0 && keel --version
```

**Cargo（Rust 1.89+）**，按发布标签构建：

```sh
cargo install --git https://github.com/pdxxxx/keel.git --tag v5.0.0 --locked --force && keel --version
```

Windows PowerShell 5.1 不支持 `&&`，请分别执行安装和版本检查。手动安装的机器从 [GitHub Release](https://github.com/pdxxxx/keel/releases/tag/v5.0.0) 下载对应平台文件，按 `SHA256SUMS.txt` 校验后替换原路径的程序。

确认输出 `keel 5.0.0`。如果仍显示旧版本，检查 PATH 顺序、npm 启动器的 `KEEL_BINARY` 和 MCP 配置中的绝对路径。重启常驻 Keel MCP 服务并刷新客户端工具列表。

### 每个项目：按需更新模板

`keel update` 不会升级程序。已初始化的项目先用 `keel update --dry-run` 查看将刷新哪些托管文件，检查本地自定义内容后再执行：

```sh
keel update
keel doctor
keel rules check --strict
keel verify --plan
```

`update` 会刷新托管块、规则索引和标准 Skills，保留项目配置、用户规则和任务。若团队已提交这些模板更新，其他机器拉取后只需检查。确认检查命令可信再执行 `keel verify`，同时查看 `coverage` 与 `gaps`。

从 4.0 升级后，`keel update` 会新增 `keel-align` 并刷新托管指引。原有任务可以继续使用，按需加入 `## 待决问题`。[宿主提醒](./commands.md#keel-hook)需单独启用。

从 3.x 升级时注意：`--lock-root` 默认使用 `project` 记忆范围。MCP 的 `gates`、`paths`、`repos` 必须是字符串数组，客户端应按请求 ID 接收响应。修正规则中的未知字段，例如将 `path` 改成 `paths`。

### 可复制的 AI 升级提示词

```text
请将这台机器实际使用的 Keel 升级到 5.0.0。先检查当前版本、PATH 中所有 keel 和 MCP 引用的路径，沿用原来的 npm、Cargo 或官方二进制安装方式，不并装第二份。npm 用 npm install -g @pdxxxx/keel@5.0.0。Cargo 按 https://github.com/pdxxxx/keel.git 的 v5.0.0 标签加 --locked --force 安装。手工安装时校验发布清单。
确认新终端的 keel --version 和新启动的 MCP serverInfo.version。不要中断正在工作的会话；如需重启宿主，请告诉我。
仅在当前已初始化的仓库执行 keel update --dry-run，保护自定义内容后再更新托管模板。不要重置配置、提交或推送。运行 keel doctor、keel rules check --strict 和 keel verify --plan；确认命令可信后运行 keel verify。报告实际路径、版本、失败项和未覆盖项。
```

## 日常怎么用

开局可用 `keel context`，需要直接关联仓时用 `keel context --linked`。它只读汇总开放任务、Git 变更、命中规则的正文、最近会话和热点。只想看一条完整规则时用 `keel rules show <id>`。


- 需求还不清楚时，先用 `keel-align` 查事实、确认选择，对齐期间不会创建文件。需要跨步骤跟进时，再由 `keel-plan` 记录任务。[每轮或会话提醒](./commands.md#keel-hook)按需安装。
- **小改动**：改前跑 `keel context --paths <file>`，改完跑 `keel verify --git`，不需要建任务目录。
- **跨会话复杂任务**：`keel task create "Refactor session refresh" --slug session-refresh`，在单份 `spec.md` 里维护目标和验收标准，完成后 `keel task archive <id>`。
- **把踩过的坑记下来**：能跑命令的写进 `.keel/config.yaml` 的 `verify.gates`，代码检查拦不住的用 `keel rules add <id> --summary "..." --paths "..." --body "..."` 记一条短规则。

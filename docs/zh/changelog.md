# 更新日志

## 5.3.1 - 2027-01-02

- Compact 支持在 `--test` 前后显式指定 Node.js 的 spec、TAP reporter，以及超时和分片选项。自定义 reporter 和显式输出目的地保留原始输出。
- 普通命令和显示管道都能识别 pytest 回溯与颜色参数，以及 Cargo/libtest 的 pretty 输出。

## 5.3.0 - 2027-01-02

- Compact 支持更多 PowerShell 显示管道，包括字面量筛选、目录表格和有限的构建与测试输出。压缩缓冲文本前会计算恢复提示的开销。
- 支持用特定的 Python 和 Node.js 模板批量读取带行号的源码，保留文件边界、声明和原始行号。用 `keel output show <id> --file src/main.rs --lines 40:55` 按文件和原行号恢复片段。
- ripgrep 和 Git 检索保留列号、统计及版本前缀。支持的 GitHub CLI 视图和远端源码读取只记录汇总计数。已安装 OpenCode 插件的用户可以用 `keel compact init --host opencode` 更新插件。

## 5.2.0 - 2027-01-02

- Compact 支持在显示管道末尾压缩文本。PowerShell 先执行 `Select-Object` 和 `Out-String`，再由 Keel 压缩最终结果。也支持常用的 `head`、`tail` 和 `cat` 显示管道。
- 新增 `Get-Content` 文件片段和 `Get-Process` 进程表格压缩。支持的 PowerShell 管道保留原生命令退出状态，进程表格只记录汇总计数。
- 保留 ripgrep 匹配及关联上下文、Git 变更和差异块位置。`git diff --numstat | Out-String` 可折叠重复目录前缀，保留每行增删数。用 `keel output show <id> --full` 恢复符合条件的筛选后文本。

## 5.1.0 - 2027-01-01

- Compact 统一采用内置高压缩策略，停用 `compact.toml`、压缩档位和压缩环境变量。用 `keel run --full -- …` 原样执行并跳过采集。原文通过 CLI 恢复，MCP 保留 17 个标准工具。
- 本地 SQLite 压缩保存符合条件的原文，首次成功写入时迁移旧索引和原文，沿用原 ID。升级前的客户端无法读取新缓存。原文保留 24 小时，最多 1,024 条、原始数据合计 256 MiB，自动清理。
- 优化排序搜索、文件列表和 Cargo 成功摘要，修复 Windows PowerShell 计算属性和文件别名改写。扩展 Podman、OpenShift、Deno、Swift、PHPUnit 等命令的过滤支持。

## 5.0.0 - 2026-12-31

- **默认使用 `compact` 档位。** 按完整输出压缩 Git、搜索与文件列表、多语言构建、测试和静态检查、运维与 CI 日志以及大型 JSON。通用过滤器折叠重复信息，按错误特征聚类。可在 `compact.toml` 中自定义过滤器。保留 4.13 的 `safe`、`balanced`、`aggressive` 档位及其对搜索和 Git 记录的无损可逆简写，`full` 原样透传。
- **用 `keel rewrite` 离线预览命令改写。** 统一的词法分析器识别 `ENV=VAL`、`cd dir &&`、`&&`、`;`、`||`、`2>&1` 和 PowerShell 语法。黑名单规则跳过已识别的交互式命令、机器可读输出和已包装的命令。
- **Windows 支持 `.cmd` 和 `.bat`。** 能识别的 npm、pnpm、yarn 和 npx 启动脚本直接交给 `node`，其余批处理经 `cmd.exe /d /s /c` 执行，启用命令扩展并关闭延迟变量展开。过滤输出时用 Windows Job Object 管理子进程。
- **用短 ID 恢复原文。** `keel output show` 接受至少 8 位小写十六进制的唯一前缀。LRU 缓存默认上限为 256 MiB，可用 `max_cache_mb` 或 `KEEL_COMPACT_MAX_CACHE_MB` 调整。仅当原文已保存且输出被截断或命令失败时，`compact` 才向标准错误打印一行恢复提示。在 `compact.toml` 中设 `footer = false` 可关闭。
- **无需配置文件，按需启用六种宿主。** `keel compact init [--global|--local] [--host <list|all>] [--dry-run] [--status] [--uninstall] [--replace-rtk]` 默认在用户范围自动检测宿主，支持 Claude Code（默认 Bash 和 PowerShell）、Codex、Antigravity、OpenCode（同一个插件兼容 V1 和 V2）、Cursor 和 Gemini CLI。显式指定 `--replace-rtk` 才会在备份 JSON 配置后替换冲突的 RTK Hook。

## 4.12.0 - 2026-12-31

- Compact 合并 `rg` 命中行和上下文行的重复路径，保留行号、列号、分隔符和每一行的完整内容。
- Git 短状态按共同目录分组，保留暂存区与工作区两列状态。差异视图保留变更行和区块标题，统计表可缩短对齐空格和重复图条。
- Go 测试摘要和常规日志可合并重复前缀，保留包名、耗时、缓存结果、警告与执行标记。恢复提供 Apple Silicon 原生程序和桌面扩展。

## 4.11.1 - 2026-12-30

- 全局指引改为从宿主的用户目录读取，不再要求每个 Orca 工作树都带有 `keel.md`。项目级引用仍使用相对路径。
- Magpie 用户可运行 `keel update --global --host codex --dry-run --json`，选择共享的 `magpieInstructions` 或按宿主生成的 `magpieHostInstructions`。Keel 不覆盖 Magpie 托管的入口。
- 本版提供 Windows x64、Intel Mac、Linux x64 和 Linux ARM64 的程序与桌面扩展。Apple Silicon 用户可用 Cargo 构建 4.11.1，或继续使用 4.11.0。

## 4.11.0 - 2026-12-29

- 未锁定根目录的 MCP 会话和 `keel index watch` 会独立监控 Git 工作树。检测到删除后等待 3 秒，再次核实本地状态并按服务端版本条件清理。旧服务没有版本标识时，监听器不会自动删除。
- 升级后的服务端会保留最近 90 个 UTC 自然日内已上报的 Compact 用量。同设备、同工作区重新注册后延续计数，重发快照不会重复累计。
- `keel init` 和 `keel update` 将项目指引放入 `keel.md`，宿主入口仅保留简短引用。用 `keel update --global --host codex --dry-run` 预览用户级指引，也支持 `claude` 和 `antigravity`。Magpie 托管的入口继续由其 Library 管理。

## 4.10.0 - 2026-12-28

- 新增 Claude Desktop 原生扩展，选择对应平台的 `.mcpb` 安装。也可运行 `keel -C <仓库> desktop install --global --dry-run` 预览直连配置。两种方式选一种即可。
- 桌面启动器将 MCP 根目录锁定在所选的本机项目，记忆仅限项目。Chat 与本地 Cowork 可省略 `root`，无需传入虚拟机挂载路径。连接时不启动后台监听。
- Desktop 本地 Code 与 Claude Code 共用 Hook。可用别名 `--host claude-desktop-code`；安装 Compact 时显式加 `--powershell` 可在 Bash 之外启用 PowerShell，不改变宿主信任和权限。
- 新增 `keel desktop status --probe`，并在 `keel doctor --global --probe` 中区分桌面注册和诊断证据。进程内 stdio 自检不等于真实桌面会话已连接。

## 4.9.0 - 2026-12-28

- 代码检索按模式分别设置客户端远程时限：Lexical 8 秒、Auto 50 秒、Deep 120 秒。显式设置更短的 `context.timeoutMs` 仍然生效。
- 搭配新版服务端，Auto 和 Deep 在规划的同时召回原始查询结果。规划超时也可以继续重排已有候选。Lexical 不调用模型。
- CLI 与 MCP 在服务端提供时展示规划缓存命中、各阶段耗时与降级原因，区分模型超时、并发容量不足、数据库异常和仅本地结果。
- 索引期间仍可搜索，继续保留有时限的同步和工作树校验。精确查找用 `--lexical --no-sync`，复杂跨文件问题可用 `--deep`。

## 4.8.0 - 2026-12-28

- 为 Antigravity 新增原生会话提醒与可选的 `run_command` 压缩。Claude Code、Codex 和 Antigravity 共用开发运维命令白名单。兼容 Claude Code 已有的 `bypassPermissions` 模式，不更改宿主权限和信任设置。
- `keel doctor --global` 可检查注册状态、Codex 信任记录、MCP 配置、当前可执行文件和自动上报开关。加 `--probe` 可实查受支持的本机 Magpie 路由提供的工具。
- `keel hook install --global --host codex,claude,antigravity --compact --with-reminder --dry-run` 批量预览安装或修复，去掉 `--dry-run` 才会写入。请在宿主中确认包装后的命令，非交互会话可能拒绝执行。
- Compact 默认向用户配置的可信服务端自动上报聚合计数。同一目标的已注册项目每五分钟后台合并上报，含近 90 个 UTC 日内符合条件的待报数据。设置 `KEEL_COMPACT_AUTO_SYNC=off` 或 `context.compactAutoSync: false` 可关闭；不上传命令、路径或输出原文。

## 4.6.0 - 2026-12-27

- 扩展 Codex 可选自动压缩的白名单，覆盖更多 Git、搜索、构建、测试和代码检查命令，支持带引号的筛选条件、含空格的相对路径和 Windows 路径分隔符。
- 新增 Docker、Compose、Podman、Kubernetes、Helm、systemd、CI 和基础设施检查等常用查询。日志查询需指定行数；持续追踪、部署、凭据读取和要求机器输出的命令不自动包装。
- 精简表格列间空白，保留数据行；合并连续重复的服务日志，保留首尾时间和省略数量。识别到的错误、警告和跳过标记仍会显示。
- 匹配到的运维命令默认只记统计，不保存明文原文。显式设置 `KEEL_COMPACT_STORAGE=full` 可保留符合条件的原文，`off` 可关闭记录。显示内容不会自动脱敏。

## 4.5.0 - 2026-12-27

- 索引未完成时照常搜索。CLI 和 MCP 合并远端结果与本地改动，按当前文件重新定位移动过的符号，剔除删除和排除的路径。服务暂时不可用时明确标记本地结果，权限拒绝仍报错。
- 精确查找可用 `--lexical --no-sync` 避免上传；兼容的服务端支持 `--deep`（MCP `deep: true`）延长模型处理时间。文件清单未变化时可恢复中断的上传。
- 用 `keel hook install --host codex --compact --dry-run` 预览可选的 Codex 自动压缩。请在 Codex 内核对改写命令和 Hook 信任状态；Keel 不处理 `PermissionRequest`，不修改信任设置。
- 扩展 Git、Cargo、Python、Node、Go、.NET、Bun、Deno 和 ripgrep 开发命令。Windows 包管理器脚本不自动包装。符合条件的输出默认在本地明文保存，处理敏感信息时请设置 `KEEL_COMPACT_STORAGE=off`。

## 4.4.0 - 2026-12-26

- 使用 `keel run --compact -- …` 精简命令输出，或用 `keel compact --format …` 处理标准输入。`keel verify` 支持 `--compact` 和 `--failures-only`，MCP 工具 `keel_verify` 可通过 `outputMode` 选择输出模式。
- 用 `keel output list` 查找记录，用 `keel output show <id> --full` 查看完整输出，无需重新执行命令。`keel gain` 展示本地节省量，只有显式执行 `keel gain --sync` 才会上传汇总统计，不上传输出原文。
- **本地存储：** 符合条件的输出默认以未脱敏的明文保存，使用系统默认文件权限，不设容量上限。运行敏感命令前可设置 `KEEL_COMPACT_STORAGE=counts` 或 `off`。
- Claude Code 的 Bash 命令可单独启用 Compact，不影响提醒 Hook。Codex 请显式使用 `keel run --compact`。
- 测试使用解析后的临时目录，CI 和正式发布共用打包流程，分别构建、验证 Apple Silicon 和 Intel 原生二进制文件。

## 4.3.1 - 2026-12-25

- 本地配置启用远端上下文时，已选用的 Hook 提醒会补充语义代码搜索指引；保持只读、零网络访问、失败不阻塞，纯本地输出和关闭提醒行为不变。
- 托管 AGENTS/CLAUDE 块增加可选语义检索提示；精确字面量、调用位置和完整上下文仍适合本地文件工具。
- Hook 集成测试隔离宿主用户配置，覆盖原生输出、配置分层、纯本地字节一致性以及零网络和文件写入。

## 4.3.0 - 2026-12-25

- 远端代码与记忆同步携带 Git worktree 身份元数据 `isWorktree` 和 `commonRootHash`。
- 主仓同步后自动清理已消失的同仓 worktree，保护当前工作区、主仓记录、存活 Git 根目录及不可用卷。
- 新增 `keel index prune --dry-run` 预览清理；`--all-missing` 可包含已消失的主仓。支持未挂载磁盘保护与孤立端点缓存清理，不删除仓库文件。
- 关联 worktree 仅上传直接归属自身的会话和本地文件，不扩展到主仓或兄弟历史；主仓同步和本地记忆搜索的既有范围不变。

## 4.2.0 - 2026-12-25

- 可选远端语义上下文：新增 `keel code search|status`、`keel index sync|watch` 和 `keel mem search --semantic`；`--no-sync` 直接查询缓存快照，远端请求默认超时为 60 秒。
- 四层配置按环境变量、仓库本地配置、用户默认配置、非敏感共享配置依次覆盖；校验密钥和符号链接，状态仅显示配置来源，不输出凭据。
- MCP 共 17 个工具，新增 `keel_code_search` 和 `keel_code_status`；共享宿主支持四个可取消远端工作线程、八仓库 LRU 监听池及按仓库同步锁，不阻塞本地请求。
- 从本地磁盘回填代码，校验内容哈希是否过期，附带生效不变量、Git 热点和字符预算；按项目归属增量同步脱敏记忆，远端不可用时回退本地搜索。

## 4.1.0 - 2026-12-18

- 新增 `keel-align`，在改代码前厘清模糊需求。六个内置技能和托管指引无需安装 Hook 即可使用。
- 在任务说明的 `## 待决问题` 或 `## Open Questions` 下记录选择。CLI 和 MCP 会显示问题状态，完成任务时提醒仍未拍板的事项。
- 可用 `keel hook install` 启用只读提醒。Claude Code、Codex 和 Gemini CLI 每轮接收上下文，Cursor 在会话开始时接收。支持在项目和本机配置中分别调整沟通提示、仓库信号和 Git 超时。
- 安装、迁移和卸载保留其他宿主配置。仓库级 Keel Hook 支持 `ablate` 与 `restore`。与 Keel 无关的 JSONC 和符号链接在 `doctor` 中只告警，写入时仍会被拒绝。

## 4.0.0 - 2026-12-14

**从 3.x 升级：** 启用 `--lock-root` 时默认只读取项目记忆。MCP 拒绝格式错误的选择参数，验证期间可能先返回其他请求的结果，客户端应按 JSON-RPC ID 对应响应。规则含未知字段时匹配会报错。升级后运行 `keel doctor` 和 `keel rules check --strict`。[升级命令和 AI 提示词](./guide/getting-started#upgrade)

- `verify --plan` 解释门禁选择、跳过原因和未覆盖路径；支持必需检查以及跨仓契约。
- 任务支持记录验收证据；保留中文 ID 和扩展元数据，重新打开归档任务时恢复到活动列表。
- 匹配时只使用生效规则，校验替代关系和门禁引用；上下文优先展示计划修改的路径和重复修复线索。
- 记忆搜索返回命中轮次，可直接读取附近的对话；MCP 可配置记忆范围。
- MCP 在长时间验证期间仍可处理读取和取消请求。

## 3.1.1 - 2026-12-08

- CLI 先解析真实路径再发现仓库，MCP 每次调用重新校验缓存工作区，确保 HOME、ceiling 和 lock-root 边界有效。
- 重命名文件同时按旧路径和新路径匹配规则与验证门禁。
- MCP 请求排队时，验证取消通知仍能及时处理。
- 迁移按仓库内脚本的实际路径匹配 Hook，识别 Windows 大小写差异，并保留无关的外部 Hook。
- 恢复空目录时，在现有事务内补齐缺失的祖先目录。
- 跨仓 Keel/custom 记忆结果返回所属仓库的 `root`，可用 `keel -C <root> mem show <id>` 或 MCP `root` 继续读取。

## 3.1.0 - 2026-12-07

- 新增只读一键摘要 `keel context` / `keel_context`，和规则正文 `rules match --body`、按 ID `rules show`。
- `task link` / `unlink` 更新关联仓而不改写任务规格；MCP 同步扩展，合计 15 个工具。
- 新增本机忽略配置 `config.local.yaml`，可覆盖仓库路径、门禁并发度与追加记忆目录；ablate 保留原文件。门禁支持 `env` 注入与 `os` 平台筛选。
- 记忆默认跨同仓 Git worktree 召回会话，可关闭；跨工作区归属预筛更快，识别更多命令字段和安全的本地路径别名。

## 3.0.0 - 2026-12-07

- Ctrl-C 会正常退出 MCP 服务并清理正在运行的门禁；单次 MCP 取消不会影响后续请求。
- 记忆高亮合并相邻和重叠区间，使用清洗后片段的 Unicode 字符偏移，并修复中英文混排片段中短语的大小写匹配。
- MCP 工具结果用标准 `_meta` 对象携带仓库信息，不再使用自定义顶层字段。JSON 文本正文不变。
- 新增通用多仓解析：支持可选配置、重复 `--repo` 和绝对路径推断；仅展开一跳，按规范路径去重，跳过未检出的关联仓，拒绝越过锁定根。
- 一个任务规格可关联任意数量仓库，支持跨仓查阅和按任务联动门禁；规则匹配支持绝对路径分组及各仓 Git 变更。
- 跨工作区会话可依据可信形状的元数据与结构化工具入参归属到多个仓库；`--scope linked` 搜索所选仓的会话、规则和任务。
- **破坏性变更：** JSON 裸数组移入 `items`，同时返回根目录元数据；没有仓库标记或多根不明确时，写入会报错。
- MCP 支持多工作区及 roots 刷新；记忆支持中英文排序与过滤；门禁支持有限并行、取消和计时。

## 2.1.0 — 2026-12-03

- **实时会话记忆检索增强**：修复 `--scope all` 下 `keel`/`custom` 文档评分倒挂，统一本仓库加权；按会话去重仅保留最高分代表轮次；跳过 `keel mem search` / `keel_mem_search` 回显（兼容前置 CLI 选项）；新增 `--exclude-session` / `excludeSession`、`--include-active` / `includeActive` 与活跃会话环境变量自动排除；校验无效 `source` 并补全 MCP `enum`。
- **任务 Slug 日期去重**：`keel task create --slug` 自动剥离前导 `YYYY-MM-DD` 日期前缀后再拼接当天日期，避免双重日期并把完整 48 字符留给正文。
- **Claude Code 入口支持（`CLAUDE.md`）**：新增 `keel init --claude` 并自动纳管已有 `CLAUDE.md`，同步打通 `keel update` 刷新、`keel doctor` 标记校验与基于 SHA-256 快照的 `keel ablate` / `restore`。
- **知识蒸馏闭环**：`keel task done` 与 `keel_task_update(done)` 返回不落盘的 `distillHint`（优先匹配未提交变更或 `HEAD` 中命中的前 10 热点文件，最多列出 3 个），并微调托管块引导及时沉淀门禁或规则。

## 2.0.1 — 2026-11-24

- **Windows 二进制图标与元数据**：通过 `build.rs` 将 `assets/keel.ico`（16–256 多尺寸）与 PE 版本信息内嵌至 `keel.exe`。
- **文档一键提示词**：在「安装与起步」补充新项目初始化与老项目升级 AI 提示词，并完善 Trellis → Keel 迁移提示词细节。
- **发版校验去硬编码**：将 `.github/check-release.mjs` 与 MCP 握手测试改为自动对齐包版本号。

## 2.0.0 — 2026-11-24

纯 Rust 单二进制正式版（`keel`）。

- **纯 Rust 单二进制收敛**：将全部 CLI 命令与 13 工具 stdio MCP 服务合并进单个 ~3.6 MiB 可执行文件；彻底移除重复 TypeScript 核心、独立 `keel-mcp` 子 crate 与双端对照脚本。
- **零依赖 npm 分发**：`@pdxxxx/keel` 精简为 ~10 KB 零依赖启动壳，安装时从 GitHub Releases 下载并校验 5 平台预编译二进制（`linux-x86_64`、`linux-aarch64`、`macos-arm64`、`macos-x86_64`、`windows-x86_64.exe`），发版流水线先完成 Release 上传再通过 OIDC Trusted Publishing 发布 npm。
- **安全升级与自检**：新增 `keel update`（只刷新托管模板与 Skills，不碰 `config.yaml`、规则和任务）、`keel doctor`（严格校验配置字段/类型、标记、git 与死路径）、全局 `-C/--root` 与简洁单行 `stderr` 报错。
- **多仓库 MCP 与 13 工具闭环**：全部 13 个工具支持最高优先级按次 `root`、`initialize` `rootUri`/`workspaceFolders`、无家目录防误写保护与 `--lock-root`，新增 `keel_rules_add`、`keel_task_update`、`keel_hotspots` 与 `keel_mem_show`。
- **门禁防挂死保护**：`verify.gates` 新增 `timeoutMs`（默认 120s，超时终止进程树）与 `maxOutputChars`（默认 16,000，保留末尾日志）。
- **记忆、Git 与迁移增强**：新增 `--scope project | all` 过滤与当前项目加权、内置 `antigravity` / `gemini` 只读适配器、嵌套 monorepo Git 路径对齐，以及多平台 Trellis 残留清理（`.agents/skills/trellis-*`、`.codex/`、`.cursor/hooks*`、`.gemini/settings.json`、`CLAUDE.md`）。

## 1.1.0 — 2026-11-24

- 新增按路径增量门禁（`verify.gates[].paths` + `keel verify --git / --staged / --base`）、`keel rules check --stale / --strict`、`keel hotspots` 与 `keel migrate scan / plan / cleanup / rollback`。

## 1.0.0 — 2026-11-24

- 首个正式版本（`init`、`rules`、`task`、`verify`、`mem`、`ablate` / `restore`、`mcp`）。

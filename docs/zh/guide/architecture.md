# 架构与磁盘格式

Keel 是一个单文件纯 Rust 可执行程序（`keel`），CLI 与 13 工具 stdio MCP 服务共用同一套源码。

## 设计边界

Keel 假设你正在使用的编码工具（Claude Code、Codex、Cursor、OpenCode、Antigravity）本身擅长规划、代码搜索和原生子 Agent 调度，因此刻意不做以下事情：

- 不定义自定义子 Agent 角色或派发规则。
- 不拦截各平台私有 `PreToolUse` / `UserPromptSubmit` Hook。
- 核心运行不依赖 Python 或 Node.js（npm 上的 `@pdxxxx/keel` 是零依赖极薄启动器，安装时从 GitHub Releases 下载并校验 SHA-256）。
- 不内置任何大模型 API 密钥依赖。
- 不强制为小改动创建任务目录。

## 代码结构

- `Cargo.toml`、`src/`：纯 Rust CLI、MCP 服务（`src/mcp.rs`、`src/mcp_root.rs`）与共享领域模块。
- `tests/`：真实子进程 CLI（`tests/cli.rs`）与 stdio MCP（`tests/stdio.rs`）集成测试。
- `npm/`：零依赖 npm 下载器（`npm/install.js`）、启动器（`npm/bin/keel.js`）与 `node:test` 测试（`npm/test.mjs`）。

## 磁盘数据格式

### 规则（`.keel/rules/**/*.md`）

```markdown
---
id: auth-token-rotation
summary: Rotate refresh tokens atomically
severity: invariant
paths:
  - src/auth/**
---

说明为什么存在这条不变量。
```

- `severity`：`invariant`、`guideline` 或 `adr`（默认 `guideline`）。
- `paths`：POSIX glob 数组（`*`、`**`、`**/`、`?`）；为空或省略表示全局规则。
- Frontmatter 必须从第 1 行 `---` 开始，只在独占一行的 `---` 处结束。

### 任务（`.keel/tasks/<YYYY-MM-DD>-<slug>/`）

- `meta.json`：`id`、`title`、`status`（`open` | `done`）、`createdAt`、`updatedAt`。
- `spec.md`：单份活文档（目标、Non-Goals、验收标准、关键决策）。
- `research/`：可选调研笔记目录。
- 归档任务位于 `.keel/tasks/archive/<id>/`，拒绝含 `..` 或绝对路径的非法 ID。
- `distillHint` 只出现在 `done` 的响应中，不写入 `meta.json`。

### 关联仓库（`.keel/config.yaml`）

```yaml
version: 1
repos:
  - name: sdk
    path: ../shared-sdk
  - name: infra
    path: /work/platform/infrastructure
```

`repos` 可省略，原本的单仓配置无需迁移。每个名称必须非空且在当前配置中唯一，路径必须非空。路径可为绝对路径或相对于仓库根；团队共享时通常优先用相对路径。Keel 会解析实际仓库根并按规范路径去重，而且只展开直接关联。双向或网状关联不会递归；CI 部分检出时会报告并跳过不可用关联。`keel doctor` 只警告缺失关联，不会删除它们；显式传入不可用仓库则报错。MCP 的 `--lock-root` 同样约束配置或任务引用的关联仓库。

跨仓任务仍在所属仓保存唯一的 `spec.md`，并在 `meta.json` 可选记录 `repos`。配置别名保存为名称，临时显式路径尽可能保存为相对路径。

### 本机私有配置

把本机覆盖写入 `.keel/config.local.yaml`，并加入 `.gitignore`。

```yaml
repos:
  - name: sdk
    path: ../sdk-worktree
verify:
  jobs: 2
memory:
  sources: [../private-exports]
```

只允许 `repos`、`verify.jobs` 和 `memory.sources`。同名仓库覆盖路径，新别名追加；并发度覆盖项目配置；记忆目录追加去重。`keel doctor` 会报告非法字段，并在 Git 工作树未忽略该文件时发出警告。只有本机配置不是仓库根标记，也不能绕过 `--lock-root`。它只留本机，不提交、不归档；`ablate` 和 `restore` 不迁移、归档或覆盖它。

### 校验门禁（`.keel/config.yaml`）

```yaml
version: 1
verify:
  gates:
    - name: typecheck
      command: pnpm typecheck
    - name: api-test
      command: pnpm --filter api test
      paths:
        - packages/api/**
      timeoutMs: 120000
      maxOutputChars: 16000
memory:
  sources: []
```

非法字段或类型错误会由 `keel doctor` 报出，并在执行门禁前 fail-closed 拦截。

`env` 为单个门禁注入字符串环境变量；键不能为空，且不得含 `=` 或 NUL。`os` 可列 `windows`、`macos`、`linux` 或 `unix`（匹配 macOS 和 Linux）。平台不匹配的门禁列到 `skipped`，不算失败。

### 记忆检索（`src/mem.rs`）

`keel mem search` 与 `keel_mem_search` 使用有界的标准库线程池扫描指定来源。符合筛选条件的对话轮次提供词频和长度统计；命中轮次按包含 IDF 和长度归一化的 BM25 风格打分，再为词语邻近、带引号短语精确命中和最近内容少量加分。全局搜索保留项目内加权，并沿用原有的搜索回声和活跃会话排除策略；结果按文件和轮次稳定排序。不建立持久索引，不使用向量、嵌入模型或网络。

检索从词边界开始匹配（可用前缀），拆分标识符和路径的同时保留整个词，并使用重叠的 CJK 双字片段。摘要以命中密集处为中心、移除 Markdown 转义、解码常见及数字 HTML 实体并合并空白。JSON 的 `score` 仍是数值，但不能和旧版线性分数直接比较；`matches` 是清洗后的 `snippet` 中排序后的 Unicode 标量半开区间 `[start, end)`，重叠和相邻的命中会合并。`🚀` 算一个标量，组合附加符单独计数。JavaScript 可用 `Array.from(snippet).slice(start, end).join('')` 取出命中文本，不要对原字符串直接调用 `slice`（按 UTF-16 代码单元计数）。

CLI 提供 `--since`（UTC 日期、RFC 3339 或以 `s/m/h/d/w` 为单一单位的时长）、`--role user|assistant|artifact` 和 `--per-session N`；MCP 对应字段为 `since`、`role`、`perSession`。缺少轮次时间戳时使用源文件修改时间。每个会话默认仍只返回一条。

联动检索对目标仓库集合统一查找并去重，可用会话头信息和结构化的路径、工作目录或工具活动证据确定项目归属。它不会把普通对话提到一个路径自动当成执行证据，也不把每个归属复制成一条会话。

跨仓 Keel/custom 命中与会话摘要包含 `root`，指向通过配置选择该文档的仓库。读取时将它作为 `-C` 或 MCP `root` 传给 `mem show`，仓库外的自定义目录也适用。外层响应的根目录仍表示发起查询的仓库。

`mem search` 和 `mem sessions` 默认将 Git 兄弟 worktree 计入 transcript 归属，适用于 `project`、`linked` 及 `all` 中的项目加权；不会重复扫描兄弟 worktree 的 Keel 规则和任务。用 `--no-worktrees`（MCP `includeWorktrees: false`）关闭；MCP 启用 `--lock-root` 时，锁定根外的 worktree 不纳入。

`keel_context` 默认 `git: true`、`includeBody: true`、`sessionLimit: 5`、`hotspotLimit: 5`。用 `git: false` 关闭 Git 变更但保留全局规则。只读结果含 `openTasks`、`changedFiles`、`matchedRules`、`recentSessions`、`hotspots`；联动时 `changedFiles` 是 `{root, files}` 分组，`matchedRules` 与 `keel_rules_match` 同形。热点属于本仓。没有仓库标记时返回 `rootFallback: true` 及空集合，不扫描 transcript。根目录元数据沿用 JSON 正文和标准 `_meta`。

### 外部 SHA-256 快照（`ablate` 与 `migrate cleanup`）

`keel ablate`（`~/.keel-ablate/<repo-hash>/`）与 `keel migrate cleanup`（`~/.keel-migrate/<repo-hash>/`）共用同一套快照引擎：

1. 拒绝工作区或备份路径中的任何符号链接。
2. 改动仓库前先将全部目标文件写入外部备份并校验 SHA-256。
3. `ablate` 剥离 `AGENTS.md` 和 `CLAUDE.md` 中的 Keel 块。迁移清理保留 Keel 块，只剥离 Trellis 块及 JSON Hook 配置中的 Trellis 项。
4. 恢复前全量检测冲突，若期间路径被改动则拒绝覆盖（除非显式传入 `--force`）。

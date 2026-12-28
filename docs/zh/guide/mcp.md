# MCP 服务

`keel mcp` 直接运行在单文件 Rust `keel` 二进制中，通过 stdio JSON-RPC 2.0（`protocolVersion: "2024-11-05"`）暴露 **17 个工具**，零外部运行时依赖。可选的远程上下文提供 `keel_code_search`、`keel_code_status`，以及 `keel_mem_search` 的 `semantic: true`；详见[配置与隐私说明](../../remote-context.md)。

## 多仓库与 MCP 聚合服务支持

单个常驻 `keel mcp` 进程即可安全并发服务多个仓库（兼容各类 MCP 聚合器或全局 Codex 配置）。全部 17 个工具均接受可选参数 `root`。

根目录优先级：单次 `arguments.root` > 启动 `--root` > 路径推断（未指定根的绝对规则路径） > MCP 会话候选 > 向上发现。客户端声明 roots 能力时，服务在初始化后及收到变更通知时发送 `roots/list`。不支持的客户端仍可通过初始化提供 `rootUri` 与所有 `workspaceFolders`。

没有固定根时，规则工具的绝对路径按所属仓库分组。每组返回 `root`、`rootFallback`、`targets` 和 `matched`；只涉及一个仓库时仍使用旧的平铺格式。Git 规则匹配或任务读取用 `includeLinked`，校验用 `linked`，记忆检索/列表用 `scope: "linked"`；均可用 `repos` 临时补充别名或路径。未指定根的联动验证可从 IDE 的首个 workspace folder 开始；普通写操作歧义时仍需明确指定根。`task` 指本仓中的任务。

发现仅认 `.keel/config.yaml` 或 `.git`，止于 HOME、文件系统根和 `KEEL_CEILING_DIRS`。没有配置的 `.keel/` 不能授权写。`--lock-root` 同时约束本仓与所有指定仓库。本机没有检出的配置关联或任务关联可以跳过；显式传入的目标不可用则报错。

`--memory-scope project|linked|all` 限制每个已选根目录可读的记忆。`--lock-root` 默认 `project`，其他启动方式默认 `all`。若还需固定仓库，应同时使用 `--root <dir> --lock-root`。`project` 只使用项目归属，`linked` 允许配置中直接关联的仓库，`all` 允许全局检索。受限模式不接受临时记忆仓库，不读取环境变量记忆目录和仓外自定义目录。搜索、列表、按 ID 打开与上下文均遵守上限。归属按整份会话判断；多项目会话的内容不会逐轮脱敏。

`keel_verify` 支持 `plan: true` 预览，或 `task` 配合 `record: true` 留存结果。验证期间仍响应读取和 ping；另一次验证及写操作排队，客户端按 JSON-RPC ID 关联结果。`gates`、`paths` 和 `repos` 要传字符串数组，元素不能为空白；类型错误不会当成全选。

[`outputMode`](../../compact-verify.md) 可选 `compact`、`full` 或 `failures-only`。省略时保留原有尾部输出，不写入 Compact。显式选择上述任一模式都可能在本地明文保存原始输出，包含其中的敏感信息。敏感操作前请在 MCP 服务进程环境中设置 `KEEL_COMPACT_STORAGE=counts` 或 `off`。仅成功缓存的检查项返回 `outputId`，在该检查所属仓库用 `keel output show <id>` 读取。MCP 仅运行已配置的检查命令，不提供任意命令执行工具。

工具的 JSON 文本正文继续返回 `root` 和 `rootFallback`；原数组仍在 `items` 中。外层 MCP 工具结果只在标准 `_meta` 对象里携带这些字段，例如 `"_meta": {"root": "/path/to/project", "rootFallback": false}`。根解析失败时，工具错误返回 `"_meta": {"root": null}`。取消验证请发送 `notifications/cancelled`，只终止该请求启动的检查进程树。

## 暴露的 17 个工具

| 工具 | 参数 | 说明 |
| --- | --- | --- |
| `keel_rules_list` | `{ root? }` | 列出 `.keel/rules/` 下全部规则 |
| `keel_rules_match` | `{ paths?, git?, includeLinked?, repos?, includeGlobal?, includeBody?, root? }` | 拉取命中指定路径或当前 git diff 的规则 |
| `keel_rules_show` | `{ id, root? }` | 按精确 ID 返回规则元数据和正文 |
| `keel_rules_add` | `{ id, summary, severity?, paths?, body?, force?, root? }` | 新增一条按路径作用域规则或 ADR |
| `keel_rules_check` | `{ stale?, root? }` | 校验 frontmatter/ID，可选检查死路径与超长规则 |
| `keel_task_list` | `{ status?, includeArchived?, includeLinked?, repos?, root? }` | 列出活跃（及可选归档）任务 |
| `keel_task_create` | `{ title, slug?, repos?, root? }` | 创建任务目录、`meta.json` 与 `spec.md` |
| `keel_task_show` | `{ id, includeLinked?, repos?, root? }` | 读取任务元数据与完整 `spec.md`，有问题时附 `openQuestions` |
| `keel_task_update` | `{ id, action: "done"\|"reopen"\|"archive"\|"link"\|"unlink", repos?, root? }` | 更新任务状态或归档；`done` 返回 `distillHint`，有未决问题时附 `openQuestionsHint` |
| `keel_verify` | `{ gates?, git?, staged?, base?, plan?, record?, outputMode?, failFast?, jobs?, linked?, repos?, task?, root? }` | 运行已配置的检查命令，支持超时终止和输出限制 |
| `keel_context` | `{ git?, paths?, task?, includeLinked?, repos?, includeBody?, sessionLimit?, hotspotLimit?, root? }` | 只读聚合开局摘要，指定任务时可返回 `task.openQuestions` |
| `keel_hotspots` | `{ commits?, limit?, root? }` | 按近期 bugfix 频次对现存文件排序 |
| `keel_mem_search` | `{ query, intent?, source?, scope?, repos?, limit?, excludeSession?, includeActive?, since?, role?, perSession?, includeWorktrees?, root? }` | 检索 7 类本地记忆源，每个会话返回最佳命中 |
| `keel_mem_sessions` | `{ source?, scope?, repos?, limit?, includeWorktrees?, root? }` | 按修改时间倒序列出最近会话摘要 |
| `keel_mem_show` | `{ sessionId, limit?, around?, before?, after?, scope?, includeWorktrees?, root? }` | 读取会话开头或命中附近的轮次 |
| `keel_code_search` | `{ query, paths?, limit?, maxChars?, lexical?, deep?, noSync?, includeLinked?, repos?, root? }` | 融合可选远端语义索引与本地工作区改动的代码检索 |
| `keel_code_status` | `{ root? }` | 查看可选远程上下文的索引状态与新鲜度 |

跨仓 `keel` 和 `custom` 命中及会话携带所属仓库的 `root`。调用 `keel_mem_show` 时将它与结果中的 ID 一并传入，仓库外的自定义记忆文件也适用。

检索与列会话时，`source: "keel"` 选择 `.keel/` 中的任务和规则，未知来源会返回工具错误。检索用 `excludeSession` 匹配完整会话 ID、后缀或 transcript 文件名 stem 的一部分；`includeActive: true` 忽略 MCP 进程中的 `KEEL_MEM_EXCLUDE_SESSION`、`CLAUDE_SESSION_ID` 和 `CODEX_THREAD_ID`，仍应用显式排除。

`rules match --body`（MCP `includeBody: true`）返回去掉 YAML frontmatter 和首尾空白的规则正文，跨仓分组也适用。省略时保持简短摘要。`rules show <id>` 按精确 ID 返回元数据和正文，找不到或 ID 不唯一时报错。

MCP `keel_task_update` 的 `link` 和 `unlink` 操作要求非空 `repos` 数组。关联时验证仓库、遵守 MCP 的锁定根，并按规范仓库路径去重。解除关联可按已保存的别名或匹配路径执行，即使本机已没有该检出。二者只更新 `meta.json`，不改用户编辑的 `spec.md`。

`mem search` 和 `mem sessions` 默认将 Git 兄弟 worktree 计入 transcript 归属，适用于 `project`、`linked` 及 `all` 中的项目加权；不会重复扫描兄弟 worktree 的 Keel 规则和任务。用 `--no-worktrees`（MCP `includeWorktrees: false`）关闭；MCP 启用 `--lock-root` 时，锁定根外的 worktree 不纳入。

`keel_context` 默认 `git: true`、`includeBody: true`、`sessionLimit: 5`、`hotspotLimit: 5`。用 `git: false` 关闭 Git 变更但保留全局规则。只读结果含 `openTasks`、`changedFiles`、`matchedRules`、`recentSessions`、`hotspots`；联动时 `changedFiles` 是 `{root, files}` 分组，`matchedRules` 与 `keel_rules_match` 同形。热点属于本仓。没有仓库标记时返回 `rootFallback: true` 及空集合，不扫描 transcript。根目录元数据沿用 JSON 正文和标准 `_meta`。

## 客户端接入配置

### Codex CLI 全局安装

```sh
codex mcp add keel -- keel mcp
```

### 通用 `mcpServers` JSON（Claude Code / Antigravity / OpenCode / Cursor）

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

如需强制锁死在单个仓库目录：

```json
{
  "mcpServers": {
    "keel": {
      "command": "keel",
      "args": ["mcp", "--root", "/absolute/path/to/your-project", "--lock-root"]
    }
  }
}
```

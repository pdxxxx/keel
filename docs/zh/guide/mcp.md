# MCP 服务

`keel mcp` 直接运行在单文件 Rust `keel` 二进制中，通过 stdio JSON-RPC 2.0（`protocolVersion: "2024-11-05"`）暴露 **13 个工具**，零外部运行时依赖。

## 多仓库与 MCP 聚合服务支持

单个常驻 `keel mcp` 进程即可安全并发服务多个仓库（完美适配 Magpie、MetaMCP、OneMCP 等 MCP 聚合器或全局 Codex 配置）。全部 13 个工具均接受可选参数 `root`。

根目录优先级：单次 `arguments.root` > 启动 `--root` > 路径推断（未指定根的绝对规则路径） > MCP 会话候选 > 向上发现。客户端声明 roots 能力时，服务在初始化后及收到变更通知时发送 `roots/list`。不支持的客户端仍可通过初始化提供 `rootUri` 与所有 `workspaceFolders`。

有多个候选时，读操作选择第一个，写操作列出候选并要求显式 `root`；绝对路径横跨仓库时请拆成多次调用。发现需要真实的 `.keel/config.yaml` 或 `.git`，不会隐式跨越 HOME、盘符根和 `KEEL_CEILING_DIRS`。单独的 `.keel/` 不授权写。所有解析结果仍受 `--lock-root` 限制。

工具的 JSON 文本正文继续返回 `root` 和 `rootFallback`；原数组仍在 `items` 中。外层 MCP 工具结果只在标准 `_meta` 对象里携带这些字段，例如 `"_meta": {"root": "/path/to/project", "rootFallback": false}`。根解析失败时，工具错误返回 `"_meta": {"root": null}`。取消验证请发送 `notifications/cancelled`，只终止该请求启动的门禁进程树。

## 暴露的 13 个工具

| 工具 | 参数 | 说明 |
| --- | --- | --- |
| `keel_rules_list` | `{ root? }` | 列出 `.keel/rules/` 下全部规则 |
| `keel_rules_match` | `{ paths?, git?, includeGlobal?, root? }` | 拉取命中指定路径或当前 git diff 的规则 |
| `keel_rules_add` | `{ id, summary, severity?, paths?, body?, force?, root? }` | 新增一条按路径作用域规则或 ADR |
| `keel_rules_check` | `{ stale?, root? }` | 校验 frontmatter/ID，可选检查死路径与超长规则 |
| `keel_task_list` | `{ status?, includeArchived?, root? }` | 列出活跃（及可选归档）任务 |
| `keel_task_create` | `{ title, slug?, root? }` | 创建任务目录、`meta.json` 与 `spec.md` |
| `keel_task_show` | `{ id, root? }` | 读取任务元数据与完整 `spec.md` |
| `keel_task_update` | `{ id, action: "done"\|"reopen"\|"archive", root? }` | 更新任务状态或归档；`done` 返回 `distillHint` |
| `keel_verify` | `{ gates?, git?, failFast?, jobs?, root? }` | 运行门禁（自带超时强杀与末尾日志截断） |
| `keel_hotspots` | `{ commits?, limit?, root? }` | 按近期 bugfix 频次对现存文件排序 |
| `keel_mem_search` | `{ query, source?, scope?, limit?, excludeSession?, includeActive?, since?, role?, perSession?, root? }` | 检索 7 类本地记忆源，每个会话返回最佳命中 |
| `keel_mem_sessions` | `{ source?, scope?, limit?, root? }` | 按修改时间倒序列出最近会话摘要 |
| `keel_mem_show` | `{ sessionId, limit?, root? }` | 查看某条会话的完整对话轮次 |

检索与列会话时，`source: "keel"` 选择 `.keel/` 中的任务和规则，未知来源会返回工具错误。检索用 `excludeSession` 匹配完整会话 ID、后缀或 transcript 文件名 stem 的一部分；`includeActive: true` 忽略 MCP 进程中的 `KEEL_MEM_EXCLUDE_SESSION`、`CLAUDE_SESSION_ID` 和 `CODEX_THREAD_ID`，仍应用显式排除。

## 客户端接入配置

### Codex CLI 全局安装

```sh
codex mcp add keel -- keel mcp
```

### 通用 `mcpServers` JSON（Claude Code / Cursor / OpenCode / Antigravity）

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
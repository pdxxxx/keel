---
layout: home
title: Keel — 面向 AI 编程的仓库规则、会话记忆与自动检查
titleTemplate: false

hero:
  name: keel
  text: 面向 AI 编程的仓库规则、会话记忆与自动检查。
  tagline: 支持 Claude Code、Codex、Antigravity、Claude Desktop 与 Cursor。单个纯 Rust 程序提供 CLI 与 17 个 stdio MCP 工具，涵盖按路径规则、7 源本地记忆、命令输出压缩、语义代码检索与定向检查。
  image:
    src: /keel.png
    alt: keel
  actions:
    - theme: brand
      text: 快速开始
      link: /zh/guide/getting-started
    - theme: alt
      text: MCP 接入
      link: /zh/guide/mcp
    - theme: alt
      text: GitHub
      link: https://github.com/pdxxxx/keel

features:
  - title: 纯 Rust 单文件
    details: 一个原生可执行文件包含全部 CLI 和 17 个 stdio MCP 工具，不依赖 Node 或 Python 运行时；支持预编译二进制、Cargo、npm，以及 Claude Desktop .mcpb 一键安装。
  - title: 按变更路径加载规则
    details: 把规则按文件路径放在 .keel/rules/ 下，只拉取命中当前 git diff 的条目，不必把整库规范都塞进一份超长 Markdown。
  - title: 按改动跑测试与检查
    details: 用 keel verify --git 只跑命中变更路径的检查命令，并明确输出 executed、coverage 和 gaps，方便确认到底跑了什么、漏了什么。
  - title: 跨工具本地会话记忆
    details: 直接读取本地日志，检索 Claude Code、Codex、Antigravity、OpenCode、Gemini、.keel/ 及自定义目录的历史记录，无需额外建库。
  - title: 命令输出压缩（Compact）
    details: 用 keel run --compact 阅读日志摘要。keel compact init 可为 Claude Code、Codex、Antigravity、OpenCode、Cursor 和 Gemini CLI 启用自动改写。用短 ID 调回已存原文。
  - title: 边改代码边语义检索
    details: 可选启用 keel code search / keel_code_search（支持 Lexical、Auto、Deep 三档模式），即使在索引期间也能把远端语义结果与本地未提交改动合并返回。
---

<div class="keel-home-section">

<div class="keel-stat-grid">
  <div class="keel-stat-card">
    <div class="keel-stat-value">1 个程序</div>
    <div class="keel-stat-label">纯 Rust 兼用 CLI 与 MCP，无外部运行时依赖</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">17 个工具</div>
    <div class="keel-stat-label">stdio MCP + Claude Desktop .mcpb 一键安装</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">7 类来源</div>
    <div class="keel-stat-label">直接读取本地文件，只读检索历史会话</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">5 平台</div>
    <div class="keel-stat-label">Linux / macOS / Windows 预编译发布</div>
  </div>
</div>

<h2 class="keel-section-heading">只用 AGENTS.md vs 加上 Keel</h2>
<p class="keel-section-lead">保留你现有的 AGENTS.md 或 CLAUDE.md —— Keel 在此基础上补齐按 diff 加载规则、定向检查和跨会话检索。</p>

<div class="keel-compare-grid">
  <div class="keel-compare-card">
    <div class="keel-compare-title">1. 项目规则</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">只用 AGENTS.md</div>
      所有规则每轮全量塞进上下文，文件越写越长，模型很容易忽略特定模块的约束。
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">加上 Keel</div>
      <code>keel rules match --git</code> 按当前 git diff 只拉取你实际改到路径的约束。
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">2. 测试与检查</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">只用 AGENTS.md</div>
      Agent 可能漏跑测试、跑错命令，或者改一行代码却等整套全量测试跑完。
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">加上 Keel</div>
      <code>keel verify --git</code> 只跑命中变更路径的检查，并给出 <code>executed</code>、<code>coverage</code> 和 <code>gaps</code>。
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">3. 会话记忆</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">只用 AGENTS.md</div>
      新开会话或在 Claude Code、Codex、Antigravity、Cursor 之间切换后，之前的排错上下文就找不到了。
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">加上 Keel</div>
      <code>keel mem search</code> 本地检索 7 类历史会话和项目文档，以前踩过的坑随时可查。
    </div>
  </div>
</div>

<h2 class="keel-section-heading">15 秒看实际效果</h2>
<p class="keel-section-lead">修改 <code>src/auth/</code> 下的单个文件，自动匹配对应路径规则并只跑相关检查。</p>

<div class="keel-demo-frame">
  <img src="/demo.gif" alt="Keel 终端演示：修改文件后用 keel rules match --git 匹配路径规则，再用 keel verify --git 只跑相关检查" />
</div>

<h2 class="keel-section-heading">安装</h2>
<p class="keel-section-lead">核心程序没有外部运行时依赖，按习惯任选一种方式；Claude Desktop 用户可直接打开 <code>.mcpb</code> 安装。</p>

::: code-group

```sh [预编译二进制]
# 从 GitHub Releases 下载对应平台的单文件原生二进制（无需 Node 或 Rust）
# https://github.com/pdxxxx/keel/releases
keel --version
```

```sh [Cargo]
# 使用 Rust 1.89+ 从源码直接编译安装
cargo install --git https://github.com/pdxxxx/keel --locked
```

```sh [npm]
# 快捷安装器：自动下载对应平台预编译 Rust 二进制并校验 SHA-256
npm install -g @pdxxxx/keel@latest
```

```sh [Claude Desktop (.mcpb)]
# 方式 1：在 GitHub Releases 下载对应系统的 .mcpb，用 Claude Desktop 打开即可一键安装
# 方式 2：使用已安装的 CLI 写入锁定到指定项目的桌面 MCP 入口
keel -C /path/to/repo desktop install --global --dry-run
keel -C /path/to/repo desktop install --global
```

:::

<h2 class="keel-section-heading">五步上手</h2>

```sh
keel init                                    # 创建 .keel/、AGENTS.md 块与 6 个技能
keel rules add auth-rotation \
  --summary "Rotate refresh tokens atomically" \
  --body "Concurrent refreshes must not invalidate the new token." \
  --paths "src/auth/**"
keel rules match --git                       # 拉取命中当前变更的规则
keel mem search "refresh token" --scope project
keel verify --git                            # 只跑命中当前变更的检查
```

</div>

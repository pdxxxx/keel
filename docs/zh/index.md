---
layout: home
title: Keel — 面向 AI 编程的仓库规则、会话记忆与验证门禁
titleTemplate: false

hero:
  name: keel
  text: 面向 AI 编程的仓库规则、会话记忆与验证门禁。
  tagline: 适配 Claude Code、Codex、Cursor 与 Claude Desktop。单个纯 Rust 二进制内置 17 个 stdio MCP 工具，按 git diff 召回规则、跨 7 源本地检索记忆，零调度锁定。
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
  - title: 纯 Rust 单文件 · 零运行时负担
    details: 一个原生可执行文件搞定全部 CLI 与 17 个 stdio MCP 工具，不依赖 Node 或 Python 运行时；提供预编译二进制、Cargo、npm 与 Claude Desktop .mcpb 一键扩展。
  - title: 按变更路径加载规则，不塞爆提示词
    details: 把约束按文件路径存在 .keel/rules/ 下，只召回命中当前 git diff 的规则，避免把全部规范塞进一份超长 Markdown 后被模型直接忽略。
  - title: 精准跑校验，覆盖与缺口一目了然
    details: 用 keel verify --git 只跑命中当前改动路径的测试与 lint，并明确输出 executed、coverage 与 gaps，不再靠 Agent 口头保证“已通过”。
  - title: 跨工具本地会话记忆
    details: 本地只读检索 Claude Code、Codex、OpenCode、Antigravity、Gemini、.keel/ 及自定义目录的历史会话，零数据库部署，踩过的坑随时找回。
---

<div class="keel-home-section">

<div class="keel-stat-grid">
  <div class="keel-stat-card">
    <div class="keel-stat-value">1 个程序</div>
    <div class="keel-stat-label">纯 Rust 兼用 CLI 与 MCP，零运行时依赖</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">17 个工具</div>
    <div class="keel-stat-label">stdio MCP + Claude Desktop .mcpb 一键安装</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">7 类来源</div>
    <div class="keel-stat-label">零数据库本地只读会话记忆检索</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">5 平台</div>
    <div class="keel-stat-label">Linux / macOS / Windows 预编译发布</div>
  </div>
</div>

<h2 class="keel-section-heading">只用 AGENTS.md vs 加上 Keel</h2>
<p class="keel-section-lead">保留你现有的 AGENTS.md 或 CLAUDE.md —— Keel 在其上补齐按 diff 精准召回、定向验证与跨会话记忆。</p>

<div class="keel-compare-grid">
  <div class="keel-compare-card">
    <div class="keel-compare-title">1. 项目规则</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">只用 AGENTS.md</div>
      所有规则每轮全量塞进上下文，文件越写越长，模型越容易无视关键约束。
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">加上 Keel</div>
      <code>keel rules match --git</code> 按当前 git diff 只拉取你实际改到路径的约束。
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">2. 测试与门禁</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">只用 AGENTS.md</div>
      Agent 要么跳过测试、要么跑错命令，或者改一行代码却苦等全量套件。
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">加上 Keel</div>
      <code>keel verify --git</code> 只跑命中变更路径的门禁，并如实报告 <code>executed</code>、<code>coverage</code> 与 <code>gaps</code>。
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">3. 会话记忆</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">只用 AGENTS.md</div>
      新开会话或在 Claude Code、Codex、Cursor 间切换工具后，之前的排错上下文就断了。
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">加上 Keel</div>
      <code>keel mem search</code> 本地检索 7 类历史会话与项目文档，踩过的坑随时召回。
    </div>
  </div>
</div>

<h2 class="keel-section-heading">15 秒看懂实际效果</h2>
<p class="keel-section-lead">修改 <code>src/auth/</code> 下的单个文件，自动命中对应路径规则并只跑命中的校验门禁。</p>

<div class="keel-demo-frame">
  <img src="/demo.gif" alt="Keel 终端演示：修改文件后用 keel rules match --git 命中路径规则，再用 keel verify --git 精准校验" />
</div>

<h2 class="keel-section-heading">安装</h2>
<p class="keel-section-lead">核心程序无任何外部运行时依赖，按习惯任选其一；Claude Desktop 用户可直接双击 <code>.mcpb</code> 一键接入。</p>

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
# 快捷分发包装器：自动下载对应平台预编译 Rust 二进制并校验 SHA-256
npm install -g @pdxxxx/keel@latest
```

```sh [Claude Desktop (.mcpb)]
# 方式 1：在 GitHub Releases 下载对应系统的 .mcpb，用 Claude Desktop 打开即可一键接入
# 方式 2：使用已安装的 CLI 写入锁定到指定项目的桌面 MCP 入口
keel -C /path/to/repo desktop install --global --dry-run
keel -C /path/to/repo desktop install --global
```

:::

<h2 class="keel-section-heading">五步日常闭环</h2>

```sh
keel init                                    # 创建 .keel/、AGENTS.md 块与 6 个技能
keel rules add auth-rotation \
  --summary "Rotate refresh tokens atomically" \
  --body "Concurrent refreshes must not invalidate the new token." \
  --paths "src/auth/**"
keel rules match --git                       # 拉取命中当前变更的规则
keel mem search "refresh token" --scope project
keel verify --git                            # 运行命中当前变更的检查门禁
```

</div>

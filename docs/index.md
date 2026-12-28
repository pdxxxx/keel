---
layout: home
title: Keel — Repo Rules, Session Memory & Targeted Checks for Coding Agents
titleTemplate: false

hero:
  name: keel
  text: Repo rules, session memory, and targeted checks for coding agents.
  tagline: Works with Claude Code, Codex, Antigravity, Claude Desktop, and Cursor. One native Rust binary with 17 stdio MCP tools — diff-scoped rules, 7-source local memory, command output compaction, opt-in semantic code search, and targeted checks.
  image:
    src: /keel.png
    alt: keel
  actions:
    - theme: brand
      text: Get Started
      link: /guide/getting-started
    - theme: alt
      text: MCP Setup
      link: /guide/mcp
    - theme: alt
      text: GitHub
      link: https://github.com/pdxxxx/keel

features:
  - title: Single Rust Binary
    details: One native executable runs both the CLI and all 17 stdio MCP tools without a Node or Python runtime. Install via prebuilt binary, Cargo, npm, or the Claude Desktop .mcpb extension.
  - title: Path-Scoped Rules
    details: Store rules by file path under .keel/rules/ and load only what matches your current git diff, keeping context short and relevant.
  - title: Targeted Verification
    details: Run only the tests and linters matching edited files via keel verify --git, with explicit executed, coverage, and gaps fields in the report.
  - title: Local Cross-Tool Memory
    details: Search past sessions across Claude Code, Codex, Antigravity, OpenCode, Gemini, .keel/, and custom dirs directly from local files with no database to maintain.
  - title: Command Output Compaction
    details: Trim verbose test, build, git, docker, and k8s logs with keel run --compact or opt-in hooks for Claude Code, Codex, and Antigravity — recover full output locally anytime with keel output show.
  - title: Live Semantic Code Search
    details: Opt-in keel code search and keel_code_search (Lexical, Auto, and Deep modes) merge remote semantic indexing with your live local edits even while indexing is running.
---

<div class="keel-home-section">

<div class="keel-stat-grid">
  <div class="keel-stat-card">
    <div class="keel-stat-value">1 binary</div>
    <div class="keel-stat-label">Pure Rust for CLI &amp; MCP, no runtime deps</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">17 tools</div>
    <div class="keel-stat-label">stdio MCP + Claude Desktop .mcpb extension</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">7 sources</div>
    <div class="keel-stat-label">Read-only local session memory search</div>
  </div>
  <div class="keel-stat-card">
    <div class="keel-stat-value">5 targets</div>
    <div class="keel-stat-label">Linux, macOS &amp; Windows prebuilt releases</div>
  </div>
</div>

<h2 class="keel-section-heading">AGENTS.md only vs. + Keel</h2>
<p class="keel-section-lead">Keep your existing AGENTS.md or CLAUDE.md — Keel adds diff-aware rule loading, targeted checks, and cross-session memory alongside it.</p>

<div class="keel-compare-grid">
  <div class="keel-compare-card">
    <div class="keel-compare-title">1. Repo rules</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">AGENTS.md only</div>
      Every rule loads on every turn; the file grows long and agents miss constraints for specific modules.
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">+ Keel</div>
      <code>keel rules match --git</code> pulls only the path-scoped rules matching files you actually edited.
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">2. Checks &amp; tests</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">AGENTS.md only</div>
      Agents skip tests, run the wrong command, or wait through the whole test suite for a one-line edit.
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">+ Keel</div>
      <code>keel verify --git</code> runs only matching checks and prints exact <code>executed</code>, <code>coverage</code>, and <code>gaps</code>.
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">3. Session memory</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">AGENTS.md only</div>
      Context disappears when you start a new session or switch between Claude Code, Codex, Antigravity, and Cursor.
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">+ Keel</div>
      <code>keel mem search</code> searches past sessions across 7 local sources so prior fixes stay easy to find.
    </div>
  </div>
</div>

<h2 class="keel-section-heading">See it in 15 seconds</h2>
<p class="keel-section-lead">Edit one file under <code>src/auth/</code>, pull only the matching rule, and run only the matching check.</p>

<div class="keel-demo-frame">
  <img src="/demo.gif" alt="Keel terminal demo showing git status, keel rules match --git, and keel verify --git" />
</div>

<h2 class="keel-section-heading">Install</h2>
<p class="keel-section-lead">No external runtime required — pick whichever distribution fits your setup. Claude Desktop users can also install the checksum-verified <code>.mcpb</code> bundle directly.</p>

::: code-group

```sh [Prebuilt Binary]
# Download the single native executable for Linux, macOS, or Windows (no Node or Rust needed)
# https://github.com/pdxxxx/keel/releases
keel --version
```

```sh [Cargo]
# Build directly from source (Rust 1.89+)
cargo install --git https://github.com/pdxxxx/keel --locked
```

```sh [npm]
# Convenience installer: downloads & SHA-256 verifies the prebuilt native Rust binary
npm install -g @pdxxxx/keel@latest
```

```sh [Claude Desktop (.mcpb)]
# Option 1: Download the .mcpb for your OS from GitHub Releases and open it in Claude Desktop
# Option 2: Register a project-locked Desktop MCP entry from an installed CLI
keel -C /path/to/repo desktop install --global --dry-run
keel -C /path/to/repo desktop install --global
```

:::

<h2 class="keel-section-heading">Five-step workflow</h2>

```sh
keel init                                    # create .keel/, AGENTS.md block, 6 skills
keel rules add auth-rotation \
  --summary "Rotate refresh tokens atomically" \
  --body "Concurrent refreshes must not invalidate the new token." \
  --paths "src/auth/**"
keel rules match --git                       # pull rules matching current diff
keel mem search "refresh token" --scope project
keel verify --git                            # run checks matching current diff
```

</div>

---
layout: home
title: Keel — Repo Rules, Session Memory & Verification for Coding Agents
titleTemplate: false

hero:
  name: keel
  text: Repo rules, session memory, and verification gates for coding agents.
  tagline: Works with Claude Code, Codex, Cursor, and Claude Desktop. One native Rust binary with 17 stdio MCP tools, git-diff scoped rules, 7-source local memory, and zero sub-agent lock-in.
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
  - title: Single Rust Binary · Zero Runtime Bloat
    details: One native executable runs both the CLI and all 17 stdio MCP tools — no Node or Python runtime required. Grab a prebuilt binary, Cargo, npm, or the one-click Claude Desktop .mcpb extension.
  - title: Diff-Scoped Rules, Not Giant Prompts
    details: Store rules by file path under .keel/rules/ and load only what matches your current git diff, instead of dumping every repo rule into one markdown file that models ignore.
  - title: Targeted Checks with Explicit Coverage
    details: Run only the tests and linters matching changed files via keel verify --git, and get explicit executed, coverage, and gaps output instead of trusting a vague "tests passed".
  - title: Cross-Tool Local Session Memory
    details: Search past debugging trails and decisions across Claude Code, Codex, OpenCode, Antigravity, Gemini, .keel/, and custom dirs — locally, read-only, with zero database setup.
---

<div class="keel-home-section">

<div class="keel-stat-grid">
  <div class="keel-stat-card">
    <div class="keel-stat-value">1 binary</div>
    <div class="keel-stat-label">Pure Rust for CLI &amp; MCP, zero runtime deps</div>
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
<p class="keel-section-lead">Keep your existing AGENTS.md or CLAUDE.md — Keel adds diff-aware retrieval, verification, and cross-session memory on top.</p>

<div class="keel-compare-grid">
  <div class="keel-compare-card">
    <div class="keel-compare-title">1. Repo rules</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">AGENTS.md only</div>
      Every rule loads on every turn; the file grows long and agents quietly ignore critical constraints.
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">+ Keel</div>
      <code>keel rules match --git</code> pulls only the path-scoped rules matching files you actually edited.
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">2. Verification</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">AGENTS.md only</div>
      Agents skip tests, run the wrong command, or burn minutes running the whole suite for a one-line edit.
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">+ Keel</div>
      <code>keel verify --git</code> runs only matching gates and reports exact <code>executed</code>, <code>coverage</code>, and <code>gaps</code>.
    </div>
  </div>
  <div class="keel-compare-card">
    <div class="keel-compare-title">3. Session memory</div>
    <div class="keel-compare-before">
      <div class="keel-compare-tag">AGENTS.md only</div>
      Context vanishes when you open a fresh session or switch between Claude Code, Codex, and Cursor.
    </div>
    <div class="keel-compare-after">
      <div class="keel-compare-tag">+ Keel</div>
      <code>keel mem search</code> queries past sessions across 7 local sources so hard-won fixes stay searchable.
    </div>
  </div>
</div>

<h2 class="keel-section-heading">See it in 15 seconds</h2>
<p class="keel-section-lead">Edit one file under <code>src/auth/</code>, pull only the matching invariant, and run only the matching verification gate.</p>

<div class="keel-demo-frame">
  <img src="/demo.gif" alt="Keel terminal demo showing git status, keel rules match --git, and keel verify --git" />
</div>

<h2 class="keel-section-heading">Install</h2>
<p class="keel-section-lead">Zero runtime dependencies — pick whichever distribution fits your machine. Claude Desktop users can also install the signed-checksum <code>.mcpb</code> bundle in one click.</p>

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
# Convenience launcher: downloads & SHA-256 verifies the prebuilt native Rust binary
npm install -g @pdxxxx/keel@latest
```

```sh [Claude Desktop (.mcpb)]
# Option 1: Download the .mcpb for your OS from GitHub Releases and open it in Claude Desktop
# Option 2: Register a project-locked Desktop MCP entry from an installed CLI
keel -C /path/to/repo desktop install --global --dry-run
keel -C /path/to/repo desktop install --global
```

:::

<h2 class="keel-section-heading">Five-command loop</h2>

```sh
keel init                                    # create .keel/, AGENTS.md block, 6 skills
keel rules add auth-rotation \
  --summary "Rotate refresh tokens atomically" \
  --body "Concurrent refreshes must not invalidate the new token." \
  --paths "src/auth/**"
keel rules match --git                       # pull rules matching current diff
keel mem search "refresh token" --scope project
keel verify --git                            # run gates matching current diff
```

</div>

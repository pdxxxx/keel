import { defineConfig } from "vitepress";

const SITE_URL = "https://pdxxxx.github.io/keel";
const OG_IMAGE = `${SITE_URL}/og-image.png`;

export default defineConfig({
  base: "/keel/",
  appearance: "dark",
  cleanUrls: true,
  lastUpdated: true,
  titleTemplate: ":title | Keel",

  head: [
    ["link", { rel: "icon", href: "/keel/favicon.ico" }],
    ["link", { rel: "icon", type: "image/png", href: "/keel/keel.png" }],
    ["meta", { name: "theme-color", content: "#090d16" }],
    ["meta", { property: "og:type", content: "website" }],
    ["meta", { property: "og:site_name", content: "Keel" }],
    ["meta", { property: "og:image", content: OG_IMAGE }],
    ["meta", { property: "og:image:width", content: "1200" }],
    ["meta", { property: "og:image:height", content: "630" }],
    [
      "meta",
      {
        property: "og:image:alt",
        content:
          "Keel — Git-diff scoped repo rules, local session memory, and verification gates for coding agents",
      },
    ],
    ["meta", { name: "twitter:card", content: "summary_large_image" }],
    ["meta", { name: "twitter:image", content: OG_IMAGE }],
  ],

  locales: {
    root: {
      label: "English",
      lang: "en-US",
      title: "Keel — Repo Rules, Session Memory & Verification for Coding Agents",
      description:
        "Git-diff scoped rules, local session memory across 7 sources, and targeted verification gates for Claude Code, Codex, Cursor, and Claude Desktop. Single Rust binary + 17 MCP tools.",
      head: [
        ["meta", { property: "og:locale", content: "en_US" }],
        ["meta", { property: "og:url", content: `${SITE_URL}/` }],
        [
          "meta",
          {
            property: "og:title",
            content:
              "Keel — Repo Rules, Session Memory & Verification for Coding Agents",
          },
        ],
        [
          "meta",
          {
            property: "og:description",
            content:
              "Git-diff scoped rules, local session memory, and targeted verification gates for Claude Code, Codex, Cursor, and Claude Desktop. Single Rust binary + 17 MCP tools.",
          },
        ],
        [
          "meta",
          {
            name: "twitter:title",
            content:
              "Keel — Repo Rules, Session Memory & Verification for Coding Agents",
          },
        ],
        [
          "meta",
          {
            name: "twitter:description",
            content:
              "Git-diff scoped rules, local session memory, and targeted verification gates for Claude Code, Codex, Cursor, and Claude Desktop.",
          },
        ],
      ],
      themeConfig: {
        nav: [
          { text: "Guide", link: "/guide/getting-started", activeMatch: "/guide/" },
          { text: "CLI", link: "/guide/commands" },
          { text: "MCP", link: "/guide/mcp" },
          { text: "Changelog", link: "/changelog" },
        ],
        sidebar: {
          "/guide/": [
            {
              text: "Introduction",
              items: [
                { text: "Getting Started", link: "/guide/getting-started" },
                { text: "Commands Reference", link: "/guide/commands" },
                { text: "MCP Server", link: "/guide/mcp" },
                { text: "Claude Desktop (.mcpb)", link: "/claude-desktop" },
              ],
            },
            {
              text: "Production & Migration",
              items: [
                {
                  text: "Existing Repos & Migration",
                  link: "/guide/brownfield-and-migration",
                },
                { text: "Upgrading", link: "/guide/getting-started#upgrade" },
                { text: "Architecture & Formats", link: "/guide/architecture" },
              ],
            },
          ],
        },
        outline: { label: "On this page" },
        footer: {
          message: "Released under the MIT License.",
          copyright: "Copyright © 2026 pdxxxx",
        },
      },
    },
    zh: {
      label: "简体中文",
      lang: "zh-CN",
      link: "/zh/",
      title: "Keel — 面向 AI 编程的仓库规则、会话记忆与验证门禁",
      description:
        "面向 Claude Code、Codex、Cursor 与 Claude Desktop 的按变更路径规则、本地跨工具会话记忆与精准验证门禁。单文件 Rust 二进制，内置 17 个 MCP 工具。",
      head: [
        ["meta", { property: "og:locale", content: "zh_CN" }],
        ["meta", { property: "og:url", content: `${SITE_URL}/zh/` }],
        [
          "meta",
          {
            property: "og:title",
            content: "Keel — 面向 AI 编程的仓库规则、会话记忆与验证门禁",
          },
        ],
        [
          "meta",
          {
            property: "og:description",
            content:
              "按 git diff 召回路径规则、本地检索 7 类会话记忆、精准运行验证门禁。单文件 Rust 二进制，内置 17 个 MCP 工具，支持 Claude Desktop .mcpb 一键安装。",
          },
        ],
        [
          "meta",
          {
            name: "twitter:title",
            content: "Keel — 面向 AI 编程的仓库规则、会话记忆与验证门禁",
          },
        ],
        [
          "meta",
          {
            name: "twitter:description",
            content:
              "按 git diff 召回路径规则、本地检索跨工具会话记忆、精准运行验证门禁。单文件 Rust 二进制，17 个 MCP 工具。",
          },
        ],
      ],
      themeConfig: {
        nav: [
          { text: "指南", link: "/zh/guide/getting-started", activeMatch: "/zh/guide/" },
          { text: "命令", link: "/zh/guide/commands" },
          { text: "MCP", link: "/zh/guide/mcp" },
          { text: "更新日志", link: "/zh/changelog" },
        ],
        sidebar: {
          "/zh/guide/": [
            {
              text: "快速上手",
              items: [
                { text: "安装与起步", link: "/zh/guide/getting-started" },
                { text: "命令参考", link: "/zh/guide/commands" },
                { text: "MCP 服务", link: "/zh/guide/mcp" },
                { text: "Claude Desktop (.mcpb)", link: "/zh/guide/commands#claude-desktop" },
              ],
            },
            {
              text: "存量项目与架构",
              items: [
                {
                  text: "老仓库接入与迁移",
                  link: "/zh/guide/brownfield-and-migration",
                },
                { text: "从旧版升级", link: "/zh/guide/getting-started#upgrade" },
                { text: "架构与磁盘格式", link: "/zh/guide/architecture" },
              ],
            },
          ],
        },
        outline: { label: "本页目录" },
        docFooter: { prev: "上一页", next: "下一页" },
        lastUpdated: { text: "更新于" },
        returnToTopLabel: "返回顶部",
        sidebarMenuLabel: "菜单",
        darkModeSwitchLabel: "主题",
        footer: {
          message: "基于 MIT 协议开源。",
          copyright: "Copyright © 2026 pdxxxx",
        },
      },
    },
  },

  themeConfig: {
    logo: "/keel.png",
    siteTitle: "keel",
    search: {
      provider: "local",
    },
    socialLinks: [
      { icon: "github", link: "https://github.com/pdxxxx/keel" },
    ],
  },
});

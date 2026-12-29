# Claude Desktop

Choose **one** registration method: Keel's native extension, Keel's CLI, or an existing integration such as Magpie. A second copy can expose duplicate tools, and different registrations may have different repository boundaries.

| Desktop surface | Local integration |
| --- | --- |
| Chat | Local MCP tools. No shell hook. |
| Cowork on this machine | Uses local MCP when the host permits it. Omit `root`; guest filesystem paths do not name host repositories. Cloud sessions cannot use a local Desktop server. |
| Code, local session | Reads shared Claude Code settings and hooks, and may also load Desktop MCP entries. It can open a worktree, while the Desktop entry remains pinned to the project selected at setup. |

These are local integrations, not an internet-facing connector, model provider or sign-in mechanism. See Anthropic's [Desktop configuration](https://code.claude.com/docs/en/desktop#shared-configuration), [local servers](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop) and [local versus remote access](https://support.claude.com/en/articles/11175166-get-started-with-custom-connectors-using-remote-mcp).

## Option A: install a native extension

1. Download the matching file and `SHA256SUMS.txt` from the [same Keel release](https://github.com/pdxxxx/keel/releases). Check its SHA-256 before opening it.
2. Install the file through Claude Desktop's extensions UI. Review the requested access and select an existing Git or Keel repository root in the **Repository** picker. If organization policy prohibits local extensions, keep that policy in place.
3. Restart Desktop and check the connection. To update a manually installed bundle, install the new version through Desktop. Updating the CLI alone does not replace the bundled binary.

| Platform | Filename |
| --- | --- |
| Windows x64 | `keel-windows-x86_64.mcpb` |
| macOS Apple Silicon | `keel-macos-arm64.mcpb` (use 4.11.0; not published for 4.11.1) |
| macOS Intel | `keel-macos-x86_64.mcpb` |
| Linux x64 | `keel-linux-x86_64.mcpb` |
| Linux ARM64 | `keel-linux-aarch64.mcpb` |

The [MCPB](https://github.com/modelcontextprotocol/mcpb) archive contains only a manifest and the matching native executable. There is no embedded credential, user configuration or installation script. Availability depends on the Desktop build and platform. A checksum is not an OS code signature.

## Option B: install a direct entry

With an installed Keel CLI, run the following from your trusted repository. The CLI uses the absolute path of the running executable and the canonical repository root. Use a stable binary location, not a temporary package cache.

```sh
keel desktop status --json
keel desktop install --global --dry-run
keel desktop install --global
keel desktop status --probe --json
keel doctor --global --probe --json
```

You can select the repository with `keel -C /absolute/path/to/repo desktop install --global`. Installation and removal require explicit `--global`; neither `init` nor `update` registers a server. Stop Desktop before editing to avoid racing its own settings writer.

Keel looks for `claude_desktop_config.json` in the user profile. Windows checks the Claude MSIX package's LocalCache Local and Roaming Claude directories, then existing local and standard roaming locations. macOS uses `~/Library/Application Support/Claude`; Linux uses the Claude folder in `XDG_CONFIG_HOME` or `~/.config`. Check `configPath` in the preview. If candidates conflict, resolve the actual file in Desktop rather than merging automatically.

Only an exact entry pointing to the current Keel executable with `desktop serve --repo <absolute-root>` is managed. Installation refuses to overwrite a different root, a custom entry or known competing registrations. To change the project, inspect the old entry, then run `keel desktop uninstall --global --dry-run` and omit `--dry-run` to apply. This removes only Keel's own direct entry; use the original manager for a bundle or Magpie. Other settings remain, though JSON formatting may change.

## Repository boundary

The dedicated launcher provides 17 tools with a locked host root and project memory. In Chat and local Cowork, ask for `keel_context` without `root` (or use `.`), then use repository-relative filters for `keel_code_search`. Foreign client workspace hints do not replace the selected project. The launcher does not start a background watch; explicit operations such as code search can still sync per [remote context settings](./remote-context.md).

This is a tool-level root lock, **not** an OS sandbox. The tools can change tasks and rules, and `keel_verify` can run the selected project's configured commands. Use trusted repositories only. A generic `keel mcp` entry created by another manager is not the locked Desktop launcher.

## Local Code and verification

For shell output compaction, use the installed CLI's [Claude Code hook](./compact-hooks.md#claude-desktop-code). The extension itself does not install a global executable, modify hook files or approve any command.

`desktop status --probe` performs an **in-process** initialization and tool-list check for recognized Keel commands. For a supported IPv4 loopback Magpie route, it requests a tool list. It does not run arbitrary commands from settings. A detected extension manifest does not establish that the extension is enabled. `doctor --global` includes the separate `claude-desktop` host and a breakdown of Chat, local Code and Cowork.

For end-to-end verification, fully quit and reopen Claude Desktop, check the connector status, then start a new local conversation: **Use only keel_context, omit root and report the selected repository. Do not run shell commands.** Confirm the returned project and the actual tool invocation. For the Code tab, check a trusted local project and compare `keel gain --project --json` before and after an eligible unwrapped command. A successful command without a new measurement does not establish compaction.

# Local Compact output over MCP

Keel exposes 17 standard tools by default. To add three local output tools,
set `KEEL_COMPACT_MCP_OUTPUT=1` in the environment of a dedicated MCP child
and start it with an explicit, locked repository. For example, in a POSIX shell

```sh
KEEL_COMPACT_MCP_OUTPUT=1 keel mcp --root /work/project --lock-root
```

A client connected to that process can read retained plaintext, including
secrets printed by commands. The client controls where tool results go next.
The setting belongs to that process. It requires default or `full` Compact
storage and a canonical repository with a valid Git or Keel marker. Keel
checks the lock, marker and storage policy when listing and calling tools.
The tools are unavailable in Desktop sessions, with implicit roots, without
a lock, in fallback directories and with `counts` or `off`. Omit `root` or pass
the exact locked absolute repository root. Guest paths, nested repositories,
siblings, workspace hints and linked scopes cannot redirect these reads.

## Calling the tools

| Tool | Example arguments | Result |
| --- | --- | --- |
| `keel_output_list` | `{"limit":10}` | Newest first. `items` includes only `outputId`, `family`, `createdAtUnix`, `partial` and `redacted`. The default limit is 20, allowed range 1–50. |
| `keel_output_show` | `{"id":"<outputId>","lines":"4:12"}` | Inclusive, 1-based lines. Omit `lines` for a preview of up to 80 lines or 8,192 Unicode scalar values. |
| `keel_output_expand` | `{"id":"<outputId>","file":"src/lib.rs"}` | Exactly one of `file`, `match`, `errors: true` or `lines`. |

Use a 32-character lowercase hexadecimal ID returned by the list tool.
File, literal and diagnostic rules follow [CLI output selectors](./compact-storage.md#recover-an-output).
For example, `{"id":"<outputId>","match":"[x].*"}` selects literal punctuation.
Unexpected arguments, malformed ranges, unavailable IDs and failed integrity
checks return a generic tool error. Use the CLI for a complete `--full` read.

Each successful tool returns one JSON text item of at most 16,000 Unicode
scalar values including JSON escaping and metadata. Check `clipped` for
omitted items, truncated previews, out-of-bounds ends and response size
limits. Read responses include `text`, `partial`, `redacted` and `preview`.
A successful filter can return empty text. The MCP envelope carries the
selected project in `_meta`.

## Delivery and accounting

Keel verifies the original capture before filtering it. It releases the
store lock before reading the body and writing to stdio. The first
nonempty delivery across CLI and MCP counts once after a successful
response flush and cancellation check. Metadata, empty results, cancelled
reads and failed writes or flushes earn zero credit. A post-delivery
accounting failure emits a generic server stderr diagnostic. A later
successful read can retry that credit.

An opted-in session skips the automatic startup watcher. Output tools
read local storage without starting watchers, sync, uploads or commands.
Other tools can start normal project watching. A later, separately initiated
aggregate sync can include the updated recovery count.

# Compact output and local gain

**Compact saves eligible output locally as plain text by default.** A command
that prints a password, token or private data can put it in the cache.
Keel does not detect or hide secrets in this text. Choose the storage mode
in the Keel process environment **before running sensitive commands**:

| `KEEL_COMPACT_STORAGE` | Behavior |
| --- | --- |
| Unset | Measure eligible output. Save complete plain-text transcripts except for recognized operations and inventory views. |
| `full` | Save complete eligible transcripts, including operations and inventory views, in plain text. |
| `counts` | Keep measurements. Existing CLI list, preview, `--lines` and `--full` remain available. |
| `off` or an unknown value | Disable recording, reading and uploading. |

[Operations and CI](./compact-hooks.md#operations-and-ci) views use the `log` measurement bucket. For matched commands, the default counts-only rule applies to both native streams and to recognized verification gates. This is a command classification, not secret detection. Piping text into `keel compact --format log` does not identify its original command and follows the normal text storage policy.

Changing modes does not delete existing records or hide displayed output.
Trusted user-configured services receive **aggregate counters by default**,
never transcripts. Set `KEEL_COMPACT_AUTO_SYNC=off` to disable scheduling.
The retained transcript cache defaults to **256 MiB**. Temporary captures
can need extra disk space. Files use ordinary OS permissions, so anyone
with access to them can read them.

## Recover an output

```sh
keel output list --json
keel output show <id>
keel output show <id> --full
keel output show <id> --lines 4:12 --json
keel output show <id> --file src/lib.rs
keel output show <id> --match 'error[E0308]'
keel output show <id> --errors --json
```

Use the same marked repository (or `-C` pointing into it). Keel resolves the
real root, not a user label, Git remote or linked project. HOME, the user
configuration directory, discovery ceilings and unmarked directories are
not Compact workspaces. `keel output show` accepts a full 32-character ID
or a **unique prefix of 8 to 32 lowercase hexadecimal characters**, including
with selectors. Only current entries in this repository count toward a match.
If the prefix is ambiguous, copy more characters from `keel output list`.
A foreign, invalid, evicted or expired ID cannot be recovered. Keel never
reruns the command.

In 5.0.0 the default `compact` profile can print a one-line recovery hint on
stderr, even in captured output. It requires a **saved transcript** and
either a truncated display or a failed child. A typical hint looks like this.

```text
[keel: 42 lines omitted | full: keel output show a1b2c3d4]
```

The suggested command opens a preview. Append `--full` for the complete
retained text. Set `footer = false` in [compact.toml](./compact-profiles.md#configuration)
to suppress the hint without changing storage. There is no hint without
an ID or in global `--json` mode. The older block profiles can still print
a full-ID hint when both output streams are terminals.

`output list` shows unexpired entries for this repository only, newest
save first. Its JSON is a bare array of `outputId`, `family`,
`createdAtUnix` (UTC seconds), `partial` and `redacted`. It contains no
paths, commands or previews, and does not count as recovery or sweep the
cache. Compare IDs before and after a captured command: not every run
gets an ID, and concurrent writers can add entries. For a linked verify
gate use its own `outputId` and `-C` pointing to that repository.

The default preview stops at 80 lines or 8,192 Unicode scalar values.
`--full` means all **retained** text. `--lines A:B` uses inclusive 1-based
line numbers; a start past the end is an error and an end past the last
line is clipped. Text goes to stdout without an extra newline. Notices go
to stderr; JSON provides `text`, `partial`, `redacted`, `preview` and
`clipped` instead. Successful JSON responses also use Keel's local root
envelope. Do not confuse it with the upload payload.

Choose one of `--full`, `--lines`, `--file`, `--match` and `--errors`. The last three
require default or full storage. After checking the entire capture, Keel
filters original records in order and preserves duplicates, line endings
and the final newline state. A filter with zero matches succeeds with empty
stdout or an empty JSON `text` string. It earns zero recovery credit.

- `--match` finds a case-sensitive literal within each line. Punctuation is
  literal. Supply 1–4,096 UTF-8 bytes without CR, LF or NUL. Use
  `--match=-flag` for a leading dash.
- `--file` compares an exact repository-relative path as text, including
  case and separators. Keel never opens that path. Use up to 4,096 UTF-8
  bytes and omit drive letters, absolute paths, empty components, `.`,
  `..`, quotes, colons, controls, outer whitespace and rename arrows.
  Supported records include numbered `rg` hits (`path:line:body`, also
  with a column), Git short `XY path` status, standard tab-indented
  modified/deleted/new-file labels and unified diff header pairs with
  counted `@@` hunks. Both patch paths must agree after paired `a/` and
  `b/` prefixes, with `/dev/null` allowed for creations and deletions.
  Keel skips ambiguous headers, quoted paths and renames. A matching
  Git patch can include its original `diff --git`, index and file-mode rows.
- `--errors` recognizes diagnostic markers such as `error[E0308]`, `FAILED`,
  panic, fatal, traceback and exception headers, plus an optional Rust
  location and up to eight consecutive stack or source-context rows.
  File and diagnostic recognition examines the first 16 KiB of a line.
  A match returns the entire line. Literal matching scans all bytes.

See [local MCP output recovery](./compact-output-mcp.md) for the separate
process opt-in and response limits.

## Local measurements

```sh
keel gain
keel gain --daily --project --json
keel gain --sync --dry-run --json
keel gain --sync
```

`gain` summarizes this user's local projects over today and the previous
89 UTC days. `--project` restricts it to the selected root; `--daily` adds
UTC dates. Families are always included. The recorder receives measured
input/output character counts, **not** bytes or preview lengths.
`expansionChars` sums positive per-run overhead; `netSavedChars` and
`netOverheadChars` express the two directions of the aggregate difference.
`estimatedTokensSaved` is `(inputChars - outputChars) / 4`, possibly
negative. This is not a tokenizer, cost or billable usage. Search savings
are unavailable. Recovery rate is distinct recovered records divided by
runs (null with no runs). The first successful `output show` for an ID
with nonempty text counts once in the original run's UTC bucket across
previews, ranges, selectors, full reads and opted-in MCP reads. Keel waits for the requested output to finish
writing and flushing. Opening an ID, an in-flight read, a failed write or
a broken pipe does not count, even if the shell treats a broken pipe as
success. Repeat and concurrent successful reads do not add more credit.

If saving the count fails **after** delivery, Keel reports that separately
on stderr and does not print the output again. You can read the same ID
again without rerunning the command or double-counting. Existing recovery
counts are not recalculated. A new CLI credit can schedule the revised
counters. MCP output reads update local counters only.

## What is stored

| OS | Local directory |
| --- | --- |
| Windows | `%LOCALAPPDATA%\keel-compact-v1` on a local drive |
| macOS | `$HOME/Library/Application Support/keel-compact-v1` |
| Other Unix | `$XDG_STATE_HOME/keel-compact-v1`, or `$HOME/.local/state/keel-compact-v1` if unset |

There is no cwd fallback or per-command storage path option. Keep these
directories on trusted local filesystems outside repositories, custom
indexing directories, shared folders and backups. Keel checks canonical
boundaries and repository markers, rejects symlink/reparse traversal and
multi-link data/lock files. Windows uses inherited permissions. On Unix,
normal file and directory creation respects the process umask. Compact
does not set a custom ACL, require a particular owner or permission mode,
or change permissions on existing files. Storage is not encrypted.

One per-user file lock serializes threads and processes with a five-second
wait bound. The versioned ledger is checksummed for corruption detection,
not authenticated against a malicious local writer. New transcripts are
separate files, not embedded in the ledger. Keel streams into temporary
files, publishes the synced output without overwriting another file, then
atomically replaces the index. It verifies length and checksum before
showing text. A failed or unsafe read does not reset the ledger. If a
save fails there may be no ID; the original command is never retried.

The directory name stays `keel-compact-v1`. On a successful write the
ledger uses format 5. Version 4 IDs keep their original text and flags until
expiry. Keel cannot restore missing parts of an older capture. `redacted`
is historical metadata only; new records always report `false`. Version
1–3 IDs retired by version 4 remain unavailable. Keel checks older ledgers'
integrity and keeps counters, prior recoveries, destinations, revisions and
acknowledgements. Listing, reporting and dry runs leave old files unchanged.
Clients limited to format 4 cannot read the new index.

The per-user ledger limits retained transcript bytes across projects using
least recently used (LRU) eviction. Set `max_cache_mb` in `compact.toml`
or override it with `KEEL_COMPACT_MAX_CACHE_MB` (integer MiB, default 256).
The limit in effect when Keel saves the ledger applies to the shared cache.
A capture larger than the budget contributes measurements without receiving
an ID. A zero budget can evict all retained text on a write. Use `counts`
to prevent new transcripts while keeping existing reads available.

A successful nonempty recovery refreshes recency for eviction without
changing the capture time or adding a second recovery credit. Listing is
still newest capture first. Outputs expire 24 hours after capture. Keel removes
expired outputs and old buckets (including unsent ones) lazily when recording,
saving a recovery or attempting to recover an expired owned ID. Listing and
read-only gain reports do not sweep files. Expiration prevents retrieval
without guaranteeing secure erasure. Without subsequent writes bytes can remain, and a process
crash can leave staging or unindexed files. Keel never scans the directory
deleting files that merely look like entries.

### What recovery preserves

Compact records original output, not the reduced display. It does not
collect argv or the process environment, but anything a command prints
can be saved. It keeps stdout first, then stderr, inserting one LF between
nonempty streams if stdout lacks a final LF. It does not reconstruct their
timing. Processing both streams may temporarily need additional disk space.

Display and preview limits do not shorten the saved output. `--full`
streams the complete stored text, including long lines and original CRLF.
`partial` can indicate that an older client only saved a prefix.
Empty output, binary or
invalid UTF-8 data, replacement characters, control characters other than
tabs and LF/CRLF, and common bidi overrides or isolates are not eligible
for recovery. This includes ANSI escape sequences. These are text and
terminal safety checks, not protection against sensitive content.

## Automatic and manual sync

Starting with 4.8, saving a measurement or a first successful recovery
can start a background upload. The first batch is due immediately. Later
changes share a five-minute window per endpoint and device key, including
the last changes before the terminal goes idle. The worker uses a small
local scheduling file alongside the ledger. It releases the ledger lock
before waiting or contacting the server. An interrupted worker's reservation
expires; new activity can resume delivery. The hook itself stays offline.

The URL and key must come from user configuration or environment variables.
Repository-local credentials work for manual sync only. The worker checks
`GET /v1/workspaces` using those credentials, then matches pending snapshots
against registered workspace keys and their original, still-marked local
roots. It rechecks each project's destination and settings. It never creates
a workspace, uploads source files, or starts a memory or code sync.
Eligible pending data includes earlier releases' counters within 90 UTC days.

To disable automatic reporting across clients, set `compactAutoSync: false`
under `context` in your [user configuration](./remote-context.md#configuration).
A repository's `.keel/config.local.yaml` can disable it but cannot override
the user opt-out. `KEEL_COMPACT_AUTO_SYNC=off` disables scheduling in processes
that inherit it, not in other running clients. Unset, `1`, `on` or `true`
respect the configured default; other values disable scheduling. Disabling
automatic reporting does not erase pending counts. They can be sent manually
or once automatic reporting is enabled. Use `KEEL_COMPACT_STORAGE=off` to
avoid recording in the first place.

`keel gain --json` shows the local `autoSyncEnabled` setting, not proof
of remote registration or delivery. `keel gain --sync` sends immediately,
even if automatic reporting is disabled. It always selects one marked root;
the service must already recognize its workspace for the authenticated
tenant/device and grant access. The context settings
must be enabled with a device key and HTTPS (plain HTTP only for literal
loopback IPs). A repository-local URL cannot borrow a user/environment
key. Redirects are not followed. Context settings are resolved locally
when recording to bind the bucket to a fingerprint of the endpoint and
key. Neither value is saved verbatim in the ledger.

Unconfigured runs stay local only. Changing the URL or device key starts a
distinct stream, never a transfer of old counts. Restore the original
settings to retry that scope. `--sync --dry-run` shows current-project
totals, eligible pending **absolute** counts, excluded buckets and the
batch limit without POSTs or state writes. The outer project totals may
include local-only and other-destination counts. Neither preview nor
ordinary gain can establish that the remote workspace exists.

```mermaid
sequenceDiagram
    participant C as Explicit gain sync
    participant L as Locked local ledger
    participant S as Context service
    C->>L: Read current pending snapshots
    L-->>C: Release lock
    C->>S: POST one absolute bucket, bearer auth
    S-->>C: 200 applied or unchanged, exact revision
    C->>L: Reopen and mark only acknowledged revisions
    L-->>C: Newer increments still pending
```

Both modes send counters via `POST /v1/compact/usage` with plain `application/json`.
Each object contains exactly `workspaceKey`, `sourceId`, `day`, `family`,
`revision`, `runs`, `inputChars`, `outputChars`, `recoveredRuns`. No
transcript, command, path, output ID, environment, query, label, device ID
or tenant claim is sent. The workspace key is the existing context hash.
The 128-bit random source is per workspace/destination counter stream,
not a machine ID. Families are `cargo-test`, `cargo-build`, `git-status`,
`git-diff`, `git-log`, `pytest`, `node-test`, `rg`, `json`, `log` and
`generic` (including unknown input families).

Each new run or distinct recovery increases the revision. Counters are
nonnegative integers at most `9007199254740991`. Retries send the same
revision unless counts changed. Each batch attempts at most 16 snapshots,
stops starting requests after 30 seconds, and caps each request at 10 seconds
or the shorter context timeout. Background batches rotate across pending
buckets, drain additional pages at the next interval, and retry a failed
batch once when idle. Further failures remain pending until new activity
or a manual sync. Manual sync processes the oldest counters first. Check
`remainingBuckets` even on success. HTTP failures (including older
services), dropped responses, malformed or mismatched acknowledgements
and `stale` are not accepted. Manual failures report sanitized reasons,
not response bodies. Check the configuration before retrying. For
stale/conflicting revisions, reconcile the stream with the service
operator; the client does not guess remote counters or advance revisions
to defeat a conflict. Do not copy or roll back a live ledger across
machines. Starting from empty state generates fresh source IDs.

## Engine and verification integration

Call `crate::compact_store::record(root, family, input_chars, output_chars,
retained)` **once** at completion per eligible run, stdin
compaction or verification gate, not once per stream. Use the absolute
marked root, measured Unicode scalar counts and an optional streamed
transcript of original text before display compaction. Supply `None` when
unsafe or unavailable. Preserve
original exit status, cancellation, failure diagnostics, proof and default
verification semantics independently. `Ok(Some(id))` permits an optional
recovery hint on an appropriate human-facing channel. `Ok(None)` and
errors must not trigger retries, alter execution outcomes, contaminate
pipes/JSON or fabricate recovery hints. The recorder does not run commands.

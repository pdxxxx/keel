# Choosing verification output

Use `keel verify --compact` to see early diagnostics and final counts from a noisy
gate. The flag changes the `output` string of each gate, not what runs or how
Keel decides the result.

```sh
keel verify --compact --jobs 1 --json
keel verify --failures-only --gate rust-tests
keel verify --full --gate rust-tests --json
keel verify --compact --plan
```

Choose at most one flag. On the existing `keel_verify` MCP tool, pass one
`outputMode` string, for example `{"outputMode":"compact","jobs":1}`. Omit the
property for the default. `null`, non-strings and unrecognized values are errors,
not requests to fall back to the default.

| CLI | MCP `outputMode` | Gate `output` |
| --- | --- | --- |
| No flag | Omitted | Existing trimmed stdout/stderr tail; no Compact recording. |
| `--full` | `full` | Uncompressed tail under the same configured limit, not an unlimited transcript or a replay. |
| `--compact` | `compact` | Bounded streaming summary from both pipes, before tail trimming. |
| `--failures-only` | `failures-only` | Compact output on failure, timeout or cancellation. Successful gates omit routine chatter but keep recognized diagnostics, warnings, execution and skip markers, totals and truncation notices. An empty `output` does not remove the gate. |

`maxOutputChars` defaults to 16,000 characters. Default and full output label
omitted text with `[truncated: omitted … chars]`; zero disables that tail bound.
Compact and failures-only still use bounded windows when the setting is zero.
Evidence and status notices can exceed a very small limit. A truncation notice
means some evidence may be missing. Text recognition is heuristic; inspect the
gate's own evidence if the required signal is absent.

```mermaid
flowchart LR
    A[Selected gate] --> B[One process group]
    B --> C[stdout drain]
    B --> D[stderr drain]
    C --> E[Gate output]
    D --> E
    B --> F[Exit status, timeout, cancellation]
    F --> E
    F --> G[Gate verdict]
    E --> H[Ordered report]
    G --> H
    G --> I[Task acceptance and optional receipt]
```

## Reading the evidence

- Check `passed`, `exitCode`, `timedOut` and `cancelled` separately from the
  displayed text. Review `executed`, `coverage`, `gaps`, `skippedDetails` and
  any `skippedRepos` for the actual selection. Gate counts are **not** counts
  of tests or database operations.
- `SKIP PostgreSQL` and `EXECUTED PostgreSQL` are distinct signals even if
  both test harnesses say `1 passed`. A passing harness, an empty summary or
  the absence of a skip message does not establish that a native test body ran.
  The verification regression fixtures emit synthetic markers, not database calls.
- `--plan` reports `ready` and `plannedCoverage`, never a successful execution.
  It runs no commands and creates no output records. `--task <id> --record`
  saves gate states and acceptance, not gate output, and cannot accompany a plan.
- The original capture is separate from the bounded display. A complete capture
  does not mean the whole transcript was shown. Only a successful local recovery
  record can supply an `outputId`; never assume recovery is available. Storage
  failure cannot change the verdict or cause the gate to run again.
- All three explicit modes measure once per started gate, including failures.
  Use `keel -C <gate-repo> output show <id> --full` for the saved transcript,
  not a replay. Recognized [operations and CI](./compact-hooks.md#operations-and-ci)
  gates record only measurements unless `KEEL_COMPACT_STORAGE=full` is explicit.
  For other gates the default [local cache](./compact-storage.md) stores
  eligible gate output as plain text, including secrets, even if the display
  omits that output. It is separate from task receipts. Set
  `KEEL_COMPACT_STORAGE=counts` to exclude new transcripts or `off` to
  disable storage. Neither setting hides the displayed gate output.
  With trusted user credentials, [aggregate counts](./compact-storage.md#automatic-and-manual-sync)
  are reported automatically. Set `KEEL_COMPACT_AUTO_SYNC=off` to disable scheduling.

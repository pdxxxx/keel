# What changes when the repository guidance is removed?

Run from the repository root in PowerShell. Set `KEEL_BASELINE` to the absolute
path of a trusted older binary for the third arm; omit it for the two-arm test.

```powershell
$env:KEEL_BASELINE = (Get-Command keel.exe).Source
cargo test --locked --test cli ablation_evidence_replay -- --nocapture
```

Each arm creates a disposable Git checkout, separate HOME and external snapshot
directory. The fixture changes a file covered by an invariant, has no configured
checks, and puts the decision at turn 45 after a boilerplate first message.
The ablated arm runs the candidate executable with the repository's Keel files
removed, then restores them and checks that the rule matches again.

Observed on Windows, 2026-12-14:

| Signal | Candidate, ablated | Installed 3.1.1 | Candidate |
| --- | --- | --- | --- |
| File's scoped rule returned | No | Yes | Yes |
| Zero checks explicitly identified | Yes | No | Yes |
| Actual user request used as session title | Yes | No | Yes |
| First read from the search result contains the decision | Yes | No | Yes |

Removing the repository files changes rule availability, while the transcript
reader and verification reporting remain properties of the executable. The old
client can reach turn 45 by raising its limit; the comparison uses the hit's
turn when supplied, otherwise the default first read.

## Separately measuring agent outcomes

Use a frozen pre-fix revision and a hidden regression check per task. Include
the unmarked-root rule, an unchanged SDK with a changed API input, a skipped
required check and a decision late in a transcript. Keep model, prompt,
budget, source revision and tools fixed. Randomize arm order, start new homes
and sessions, and never let one arm see another arm's transcripts or fixes.
For a no-Keel arm also remove MCP and CLI access after ablation.

Record one row per trial: task, arm, first-patch acceptance, violated invariants,
reintroduced bugs, missed repositories, false completion, tokens, user
interventions and elapsed seconds. Compare paired outcomes for the same task.
The table above measures deterministic tool signals only; model performance
requires independent agent trials.

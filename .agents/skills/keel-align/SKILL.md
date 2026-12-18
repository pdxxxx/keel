---
name: keel-align
description: Clarify ambiguous goals, weigh competing approaches, or talk through a proposed solution before changing code.
---

# Keel Align

Use this when assumptions matter, several paths look plausible, or the user wants to think a solution through. Skip clear, small edits. Keep exploration read-only. Do not create a task or write a spec during alignment.

1. Read the relevant code and run `keel context`, `keel rules match --body <paths...>` and `keel mem search "<topic>"`. Look up facts yourself. Ask the user only for decisions the evidence leaves open. The host chooses how to explore.
2. Identify the outcome behind the requested approach. Point out a faulty premise, hidden cost or simpler route while explaining what it changes for the user.
3. For a moderately ambiguous request, ask one round of one to three questions. For complex or high-risk work, ask in rounds. Group independent decisions whose prerequisites are settled. Save dependent details until the answers make them relevant.
4. For architecture, flows or tradeoffs, sketch the options before asking (ASCII in a terminal, Mermaid in rendered docs). Give each question a recommended default and a short reason so “go with your recommendations” is enough.
5. Once the choices are settled, summarize the goal, explicit non-goals and decisions. Wait for user confirmation before editing. Then do single-turn work directly. For multi-step, cross-repository or cross-session work, use `keel-plan` to save the agreement in one `spec.md`.

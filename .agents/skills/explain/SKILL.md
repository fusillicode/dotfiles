---
name: explain
description: Explain or clarify system behavior, interactions, data flows and domain concepts from evidence.
---

## Evidence

- Distinguish design intent (decision records), possible behavior (code and contracts) and observed events (live evidence and deployed revision).
- Correct stale assumptions. State material uncertainty and what would resolve it. Leave active incident investigation to `$diag`.
- Link exact sources only when they materially help verification or exploration.

## Explanation

- Lead with the rule. For every non-trivial concept, trace a concrete example from realistic input to observable outcome. Label illustrative data.
- Explain why key steps matter. When useful, vary one input to show how the outcome changes. For clarification, target the missing idea.
- Honor the requested format. Prefer prose for simple rules and tables for comparisons.

## Interactions

For each flow, use one format below. Never retell the steps in prose or arrows.

1. Use `$archviz` only for HTML sequence diagrams, never standalone tables. Link the diagram when requested or useful for complex flows or payload comparisons.
2. For simple ordered flows within the inline limits, draw a fenced text sequence diagram. Keep arrows fixed-width and labels on the right.
3. Otherwise use numbered steps.

```text
Client    API      DB
  │───────►│        │  Get
  │        │───────►│  Query
  │        │◄───────│  Rows
  │◄───────│        │  OK
```

- Show only verified ordering. Label conditions, independent triggers and concurrent paths.
- Keep sources read-only. Save only explanation artifacts under shared artifact rules. Escape source text in HTML.

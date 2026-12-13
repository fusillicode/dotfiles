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

Default to an inline sequence diagram, even for simple exchanges. Align participants, lifelines and arrows in a fenced text block. Keep labels short.

```text
Client          API         Database
  │              │              │
  │── Request ──►│              │
  │              │── Query ────►│
  │              │◄── Result ───│
  │◄── Response ─│              │
```

- Show only verified ordering. Label conditions, independent triggers and concurrent paths. Split crowded flows.
- Use `$archviz` for requested HTML sequences or when side-by-side scenarios, payload differences or complex flows benefit from HTML. Answer in chat and link the artifact.
- Keep sources read-only. Save only explanation artifacts under shared artifact rules. Escape source text in HTML.

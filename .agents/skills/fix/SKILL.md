---
name: fix
description: Repair selected findings from a supplied or immediately preceding audit.
---

Use the supplied audit first. Ask for the audit or `Scope` if missing.

- `$fix` and `$fix all` select only `Fix` findings. If none qualify, say so and stop.
- Explicit IDs select only those findings, including named `Skip` items.
- `Decide` requires the user's choice before editing.

## Workflow

1. Group related findings by affected behavior. Before editing, verify each against current code. Confirm root cause, behavior to preserve and expected checks. Follow [Repo work](../../shared/repo-work.md) for regression testing before and after each fix.
2. Ask when behavior or authority is unclear. Block only affected findings and their dependents. Continue independent work.
3. Apply durable, proportionate root-cause fixes. Preserve unrelated behavior.
4. Verify each group together. Isolate failures, repair what you can and block unverified fixes. Follow Repo work for formatting and final inspection.

Report each selected ID in order, e.g. `A1: fixed`. Give brief evidence for `stale` (no longer applies) or `disproved` (original claim incorrect). For `blocked`, state the blocker and any unresolved checks.

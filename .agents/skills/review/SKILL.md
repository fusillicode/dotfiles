---
name: review
description: Read-only change-request review with stable R# findings. Use only for `$review` or a top-level `review` command with a change-request URL.
---

# Review

Review is read-only. Preserve stable `R#` identifiers and concise output.

## Method

1. Resolve the exact URL, source SHA, target SHA, merge base, and current discussions. When an available discussion-collection role supports the resolved host, delegate collection to that role in all-discussions mode; otherwise collect in the parent. Keep review judgments in the parent.
2. Before using a checkout, verify it is clean, available for this review, and in the reviewed repository with `HEAD` at the resolved source SHA. Otherwise read Git objects at that SHA or, when a checkout is needed, use the repo-work guide to create a sibling at that SHA.
3. Read repo guidance and map the changed behavior from the diff and affected artifacts. Start with relevant regions. Read full files, callers, tests, configuration, or contracts as needed.
4. Follow affected callers, branches, variants, and configuration through success, error, fallback, retry, cancellation, and compatibility. Check applicable risks in correctness, security, data loss, regressions, concurrency, failure handling, performance, architecture, tests, and docs. Trace executable behavior before docs or style.
5. Confirm or disprove each candidate with a location, reachable scenario, and source evidence.
6. Before writing finding blocks, remove candidates already raised in the discussion snapshot, including equivalent issues phrased differently.
7. Run focused read-only checks when they can validate a candidate or changed contract.
8. For a non-trivial review, or when a finding suggests another risk, perform a separate miss-hunt for a different failure class.
9. Before reporting, refresh only the source SHA. If it differs from the reviewed SHA, output only a stop notice with both SHAs.

For `deep`, trace callers, state, boundaries, and failure paths further. Use the same output format.

## Output

Use one block per finding:

```markdown
R1 P1 logic relative/path.rs:123

<one concrete review question>

Risk: <real consequence>
Issue: <wrong behavior and evidence>
Fix: <small fix and focused test>
```

Use priorities `P0` through `P3`. Use a concrete tag such as `logic`, `security`, `test`, `perf`, `arch`, or `docs`.

End with:

```markdown
URL: <reviewed URL>
Commit: <short SHA> | <subject>
Next: recheck
```

If no confirmed or concrete unresolved issue remains, output `No comments.` followed by the same footer with `Next: done`.

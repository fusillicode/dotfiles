---
name: review
description: Read-only change-request review with stable R# findings. Use only for `$review` or a top-level `review` command with a change-request URL.
---

# Review

1. Resolve URL, source and target refs and SHAs, merge base and all discussions. Delegate all discussions to `mr_collector` when supported. Keep judgments in the parent.
2. Read Git objects or use a clean, available checkout of the reviewed repo at the source SHA. If needed follow [repo work](../../shared/repo-work.md) for a linked worktree at that SHA.
3. Read repo guidance and trace the diff through affected artifacts, callers, variants, state, boundaries, configuration, contracts and tests.
   - Follow success, error, fallback, retry, cancellation and compatibility paths.
   - Check correctness, security, data loss, regressions, concurrency, failure handling, performance, architecture, tests and docs. Prioritize executable behavior.
4. Verify each candidate with location, reachable scenario and source evidence. Run useful focused read-only checks. For non-trivial changes or signs of further risk, make a second pass for a different failure class.
5. Suppress equivalent unresolved comments. Report resolved concerns only with evidence explaining why they persist or recurred.
6. Refresh both refs, SHAs and the merge base before reporting. Revalidate on retargeting (even at the same SHA), source ref or SHA changes, or a new merge base.
   - If only the target SHA changed, recheck [ACKs](../../AGENTS.md#ack) for all candidates, including omitted ones, against the new target. Ignore unrelated changes.
   - Refresh discussions, review the delta and revalidate affected candidates once. On a second relevant change, report the changed revisions and stop without stale findings.

Use [findings](../../shared/findings.md) with URL and source SHA.
Header `R# · priority · category · anchor`. Verify inline anchors in the reviewed diff. Use `path:line`, `old side path:line` for deletions, or `MR-level comment` when no line fits. Put evidence links in the body.
Open each finding body with one short plain-text question on its own line. Ask whether the fault named in Issue occurs under its trigger, if any. Example: If the first write times out, does the retry append a second header?

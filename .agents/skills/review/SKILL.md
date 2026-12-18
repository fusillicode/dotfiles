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
6. Refresh both refs, SHAs and the merge base before reporting. Revalidate on retargeting (even at the same SHA), source ref or SHA changes, or a new merge base. Ignore target SHA changes alone.
   - Refresh discussions, review the delta and revalidate affected findings once. On a second such change, report the changed revisions and stop without stale findings.

Use [findings](../../shared/findings.md) with URL, source SHA and R# IDs. Omit classification.
Before Issue, ask one conversational question on its own line confirming what happens now. Example: “We still accept expired tokens here, right?” Use `right?` or `no?` naturally. No fix requests, blockquotes or emojis.

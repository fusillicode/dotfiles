---
name: check-comments
description: Thoroughly assess review feedback and recommend durable fixes. Read-only.
---

## Scope

- Assess in the parent. Check pasted text locally without requiring an MR or guessing threads.
- Remote collection requires `mr_collector` and the exact change request.
- Request all unresolved review discussions or only specified discussion IDs/URLs. For exact requests stop on standalone notes, resolved discussions or mismatches.
- Report incomplete coverage.
- Remote comments only: assess against the published source SHA and diff.
- Check relevant local commits and working changes on the matching branch for fixes or changed behavior.
- Use already fixed for published fixes and fixed locally for unpublished ones.

## Assessment

- Follow repo guidance.
- Trace each claim through callers, tests, config, contracts and history. Verify reachable scenarios and root causes with code evidence.
- Passing tests alone cannot refute a claim.
- Check relevant success, error, fallback, retry and cancellation paths.
- Assess correctness, compatibility, security, data integrity, performance, architecture and test coverage.
- Check API, wire, schema, storage, operations and migration risks.
- Look for missed issues. Separate defects from preferences.

## Output

Use [findings](../../shared/findings.md) with C# IDs in input order. Cover all requested threads. Group duplicates. Classify by facts regardless of acceptance:

- valid, partially valid: cite the ACK and explain why [acceptance](../../AGENTS.md#ack) still holds for each covered part. Evaluate alternatives and recommend a durable, proportionate fix for remaining valid concerns.
- fixed locally, already fixed: Issue and existing Fix.
- invalid: Evidence only.
- unclear: Issue and Unknown.

Flag dependencies, conflicts and required ordering.

For requested remote replies pass findings, verified thread/comment IDs, exact comment text, source and target refs and SHAs, and merge base to [reply-comments](../reply-comments/SKILL.md).

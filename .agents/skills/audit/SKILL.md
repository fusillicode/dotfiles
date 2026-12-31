---
name: audit
description: Thorough read-only audit or re-audit of local changes with stable A# findings.
---

1. Resolve scope and record the current baseline, including relevant untracked and generated files. For `again`, reuse the same target’s prior scope unless overridden. Flag missing history.
2. On every audit start one new read-only `reviewer`. Give it the full in-scope change, requirements and baseline without prior findings or conclusions.
3. Independently audit as parent. Read repo guidance and trace intended and preserved behavior.
   - Follow callers, parallel paths, configuration and contracts through success, errors, fallback, retries, cancellation and compatibility.
   - Check applicable logic, policy, Rust source and builds, security, data loss, concurrency, performance, architecture, APIs, dependencies, storage, tests and docs.
   - On re-audit verify fixes, trace regressions and challenge earlier assumptions across the original change. Reuse valid evidence.
4. Compare both investigations on the same baseline. Validate and deduplicate candidates using reachable scenarios, locations and evidence. Run focused read-only checks when useful. If independent coverage is missing, report findings and mark the audit incomplete.

## Output

Use [findings](../../shared/findings.md). Start with `Scope: <target and revision>`. Report every confirmed defect except [verified acceptances](../../AGENTS.md#ack). Omit those even from `Skip`. Keep surviving A# IDs and allocate above the highest prior ID.

Weigh supported triggers, consequences, existing recovery and accepted trade-offs against repair complexity, maintenance and regression risk. Classify independently of priority:

- Fix: benefit justifies an in-scope repair.
- Skip: explain in Trade-off why keeping current behavior is preferable.
- Decide: ask the user in Decision and state the material trade-off.

Note uncertain exposure in Impact. Put unconfirmed risks under Unresolved risks with Unknown and no A#.

---
name: ack
description: Add or update ACK comments only on explicit acknowledgement requests, including plain ack commands.
---

Respect read-only scope. Continue unblocked selections. Leave resolution and removal to fixes.

1. Match each reference to one issue. Never expand a singular request. On zero or multiple matches, ask which and wait before discussing disposition or editing.
2. Verify current material impact. Reuse explicit decisions and reasons. Ask for missing reasons. If undecided, offer accepted, deferred and unassessed. Never infer acceptance.
3. Replace the whole ACK block in place or add one at the narrowest owner. Fall back to module documentation. Ordinary comments only. No docstrings, directives or code changes.
4. Verify the diff matches the decision and preserves behavior. Run `rg -n '\bACK:[ADU] '` on edited files. Require one complete summary per selected issue. Report locations and verification gaps.

```text
ACK:<letter> <scenario and consequence on one line>
WHY: <required rationale>
IF: <concrete reassessment trigger>
```

Explain [both acceptance reasons](../../AGENTS.md#ack) for A, why repair was deferred for D or why evaluation was postponed for U. Omit `IF:` without a concrete trigger.

---
name: dive
description: Pressure-test ideas one question at a time. Write a reviewed Markdown brief and propose tickets for implementation work.
---

## Interview

1. New dive → fill the [template](template.md), create `dive.md` in a [dedicated directory](../../shared/artifacts.md) and share its path before the first question. Resume → update only the identified brief in place. Confirm scope, refresh stale facts and recheck readiness.
2. Verify prerequisites read-only. Reuse evidence, delegate substantial independent investigations and seek counterexamples.
3. Ask one material question in chat and wait. Ask only what evidence cannot settle. Verify conditions before accepting conditional decisions.
4. Save material changes before continuing. Skip clarification-only writes. Edit only the brief. Implementation requires a separate request.

Prefer the simplest sound choice for this workflow. Explain tradeoffs. Resolve safety and architecture questions before readiness. For other material unknowns, record what could change the decision and when to revisit it.

## Brief

Follow the template order. Omit empty or irrelevant sections and fields. Redact sensitive details. Keep the brief self-contained. Summarize evidence beside each decision, link supporting material and remove superseded discussion.

## Readiness

- Implementation work → follow [implementation](implementation.md) during planning and after review.
- Every dive → once decisions are settled, request an [independent review](../../shared/dive-review.md) of executability. Can a fresh agent understand, execute and verify the outcome without guessing material decisions?
- Until plan decisions and prerequisite approvals are settled and all required reviews pass → keep or restore `State: exploring` and report blockers and path.
- On success → set `State: ready` and report the brief path. Stop here for research-only dives.

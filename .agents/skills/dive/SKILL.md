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

- Follow [implementation](implementation.md) throughout implementation dives.
- Once decisions settle, [review](../../shared/dive-review.md) executability. Turn implementation risks into acceptance checks. If findings share a cause, consider simplifying the design.
- Two brief review rounds per dive per session, one attempt per review type per round. Interruptions count. Retry interrupted, incomplete or demonstrably mistaken reviews, or those affected by corrections or new evidence. Material changes invalidate all passes without resetting the limit.
- Once decisions are settled, prerequisites approved and all reviews passed, set `State: ready` and report the path. Stop for research-only dives.
- Otherwise keep or restore `State: exploring`. If still blocked or another round is unavailable, report blockers and path, then stop.

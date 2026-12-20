---
name: slice
description: Turn an approved dive breakdown into reviewed Markdown tickets. Resume a set or publish it on request.
---

## Start or resume

1. Identify the brief and existing index. Ask if ambiguous.
2. Before drafting, on resume and before publication, refresh facts and reread the brief. Require `State: ready`, both plan reviews passed and explicit approval of the current breakdown. If missing or stale, stop and return to `$dive`.
3. Use [artifact rules](../../shared/artifacts.md) for one Markdown file per ticket and a local index. Track the brief path, stable set and ticket IDs, ticket paths, blockers, reviews and publication progress.
4. Reuse the index on resume. Check existing drafts against numbered decisions and the approved split before continuing or publishing.

## Draft

Follow [incremental delivery](../../shared/incremental-delivery.md). Use project terminology and respect approved scope. Keep each ticket self-contained and include only relevant details.

- ID, type, title, outcome, purpose and exclusions
- Hard blockers by ID or none. Explain why each blocks work and what it delivers. List merge position separately.
- Component responsibilities, interfaces, precedents, decisions and rejected alternatives with reasons. Leave routine coding choices open.
- Intermediate behavior, approved exceptions with evidence, test surfaces and observable acceptance checks
- Optional background by decision number or brief section. Exclude local paths and sensitive context.

## Validate

Both levels of [independent review](../../shared/dive-review.md) must pass.

1. One fresh reviewer per ticket — check scope, failure handling and verification. Can the agent proceed without guessing once stated prerequisites land?
2. Separate whole-set reviewer — trace decisions and checks to tickets. Flag gaps, contradictions, overlaps, cycles, false or missing blockers, unsafe merge states and early activation.

- Draft changed or contradicts a settled decision → correct as needed and repeat affected individual reviews and the collective review.
- Material plan change or unresolved architecture → pause all work, mark the set superseded and return to `$dive`. Preserve drafts and external records. Require fresh plan reviews and breakdown approval before regenerating.
- Split alone changes → return to `$dive` for safety checks and renewed approval.

Report the index path, reviewed status, unblocked work and blockers separately. Never implement, deploy or activate. Stop unless publication was requested. Only then follow [publication](publication.md).

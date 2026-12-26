---
name: slice
description: Turn an approved dive breakdown into reviewed Markdown tickets. Resume a set or publish it on request.
---

## Start or resume

1. Identify the dive directory and `dive.md`. Ask if ambiguous. For a legacy standalone brief, agree on migration before creating adjacent files.
2. Before drafting, on resume and before publication, refresh facts and reread the brief. Require `State: ready`, both plan reviews passed and explicit approval of the current breakdown. If missing or stale, stop and return to `$dive`.
3. On first expansion create `slices/` beside the brief. Use [artifact rules](../../shared/artifacts.md) and `agg arty --path` for new files. Once the index exists, link to `slices/index.md` under Slices in the brief.
4. Resume from `slices/index.md`. Check drafts against brief decisions and the approved split before continuing or publishing. Cite decision IDs exactly, including legacy numbers. Reuse recorded IDs and publication mappings.

## Files

- Only when creating files, fill the [index.md template](index-template.md) or [slice template](slice-template.md). Keep headings in order and omit irrelevant fields. Limit the index to navigation, status and publication records.
- Name files `NN-<short-topic>.md` in approved order, starting at `01`. Independent slices also get consecutive IDs. Work may proceed in parallel. Merge in ID order.
- State merge order separately from blockers on every slice. After insertion update the next slice’s merge order.
- Keep assigned IDs and filenames stable, even before publication. Insert between `01` and `02` as `01a`, `01b`, etc. Use the same IDs in links, blockers and publication. Never reuse IDs. If no ordered ID fits, pause and agree on the revised order.

## Draft

Follow [incremental delivery](../../shared/incremental-delivery.md). Use project terminology and respect approved scope. Keep each slice self-contained. Leave routine coding choices open. Link blockers by relative filename and cite brief decisions for optional background.

## Validate

Both levels of [independent review](../../shared/dive-review.md) must pass.

1. One fresh reviewer per ticket: check scope, failure handling and verification. Can the agent proceed without guessing once stated prerequisites land?
2. Separate whole-set reviewer: trace decisions and checks to tickets. Flag gaps, contradictions, overlaps, cycles, false or missing blockers, unsafe merge states and early activation.

- Draft changed or contradicts a settled decision → correct as needed and repeat affected individual reviews and the collective review.
- Material plan change or unresolved architecture → pause all work, mark the set superseded and return to `$dive`. Preserve drafts and external records. Require fresh plan reviews and breakdown approval before regenerating.
- Split alone changes → return to `$dive` for safety checks and renewed approval.

Report the index path, reviewed status, unblocked work and blockers separately. Never implement, deploy or activate. Stop unless publication was requested. Only then follow [publication](publication.md).

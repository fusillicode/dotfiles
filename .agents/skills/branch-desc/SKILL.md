---
name: branch-desc
description: Update the current branch’s open change request description from published changes.
---

1. Require exactly one open change request matching the source repository and branch, regardless of author. Ignore local edits and unpushed commits.
2. Use published source and target SHAs. Apply [description rules](../../shared/change-desc.md) relative to this skill’s resolved path.
3. Skip only if accurate, materially complete and compliant with description rules.
4. `$branch-desc` or an explicit request to update the description authorizes one description-only update.
5. Re-fetch by repository and exact ID before writing. If state, source SHA, target ref or SHA, or description changed, reassess first.
6. Re-read to verify the saved description. Report URL, source SHA and changed sections.

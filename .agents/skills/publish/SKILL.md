---
name: publish
description: Publish the current branch and create or update its change request.
---

Explicit `$publish` authorizes one commit if needed, a push and the MR operations below. Include all staged, unstaged and untracked changes unless explicitly scoped.

## Branch

1. Inspect repo guidance, changes and commits. Confirm current branch, origin, destination ref and target. Look up the MR before pushing only if needed to determine the target.
   - Stop on ambiguity, detached HEAD, protected source or source equal to target.
   - Record the remote branch SHA or confirmed absence. If present, require it to be an ancestor of HEAD unless the personal rebase exception applies.
2. Follow [repo work](../../shared/repo-work.md) and applicable language gates. Block publication on failed or unverified required checks.
   - For scoped publication, verify HEAD plus only the selected changes in isolation. If they depend on excluded work, stop without expanding scope.
3. Stage only in-scope changes and required formatter output. Preserve excluded work, including staged hunks. Follow [commit rules](../../shared/commit-msg.md).
   - Default to a new commit. Never create an empty commit.
   - Amend only on explicit request. Keep the message unless inaccurate, noncompliant or replacement requested.
4. Recheck the remote ref before pushing. Stop on change.
   - Normally use `git push --no-follow-tags --recurse-submodules=no --set-upstream origin HEAD:refs/heads/<branch>`.
   - For the rebase exception or an explicitly requested amend of the recorded published tip, use `git push --no-follow-tags --recurse-submodules=no --force-with-lease=refs/heads/<branch>:<recorded-oid> origin HEAD:refs/heads/<branch>`.

## Change request

After pushing, resolve the open MR by exact source repository and branch. Stop on ambiguity or source SHA mismatch. Base titles and [descriptions](../../shared/change-desc.md) on published changes.

- None: create a draft targeting the requested branch or repo default. Assign yourself.
- Existing: update by exact ID only when needed. Send only affected fields. Preserve target, draft status and assignees.
  - Update the title only if stale or materially incomplete.
  - Skip the description only if accurate, materially complete and compliant with description rules.

Verify the saved result and source SHA. Report URL, state, assignees, target, commit and pushed ref.

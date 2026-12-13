---
name: rebase
description: Rebase explicitly requested branches or MR stacks. Push only on request.
---

# Rebase

For stacks only, first read [Stacked branches](references/stacked-branches.md).

1. Confirm repo, branch, remote and base. Read repo guidance and require a clean worktree. Fetch the base and record its SHA and each original branch SHA in chat before rewriting.
2. For authorized pushes only, require one URL from `git remote get-url --push --all <remote>`.
   - Record each full destination ref and its SHA from that URL.
   - If absent, stop and suggest `$publish`. Stop on lookup errors or if the fetched remote tip is not an ancestor of the original local tip.
3. Recheck each local tip immediately before rebasing. Stop on drift.
   - Use `git rebase --no-update-refs <base-sha> <branch>`.
   - Resolve conflicts when confident. Ask when intent is unclear.
   - After conflict resolution follow [repo work](../../shared/repo-work.md) for focused checks and formatting. Otherwise rely on CI.
4. Verify base ancestry and inspect the resulting commits and diff.
5. Before each authorized push, recheck its destination URL and ref SHA. Stop on change.
   - Run `git push --no-follow-tags --recurse-submodules=no --force-with-lease=<ref>:<original-remote-sha> <remote> <new-sha>:<ref>`.
   - Verify that ref immediately afterward.

Report base, old/new SHAs, conflicts and push status. On failure stop, report current state and explain recovery using the original SHA or reflog.

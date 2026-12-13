# Stacked branches

1. Preflight the whole stack before rewriting. Confirm parent order and each branch’s original commit range.
2. Stop on ambiguous boundaries or merges in any range (`git rev-list --merges <old-base>..<old-tip>`).

3. Rebase parent first with `git rebase --no-update-refs --onto <new-base> <old-base> <branch>`. Use the fetched base for the root and each rewritten parent SHA for its child.
4. Compare old and new branch-only ranges.
5. Finish all rebases before pushing parent first.
6. On failure distinguish pushed, unverified and pending branches.

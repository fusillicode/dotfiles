# Linked worktrees

1. Run Git from the intended checkout. Resolve the base SHA from the request, then the skill, then repo mainline. Clarify conflicts or dependencies on uncommitted work.
2. Honor explicit destinations. Otherwise use `~/data/worktrees/`. For `<repo>`, strip leading dots from the main checkout name. Replace branch slashes with hyphens.
   - Development: `<repo>-<branch>`. Follow branch naming rules.
   - Review: `<repo>-review-<source-branch>`. Substitute the short SHA for an unknown branch.
3. Reuse matching worktrees. On default path conflicts append the short SHA. Never overwrite occupied paths.
4. Create with `git worktree add` at the exact SHA. Use a fresh task branch for development and detached HEAD for read-only isolation.
5. Before use or reuse verify repository identity, absolute path, branch or detached state and expected SHA. Reviews require a clean checkout.

Report path and branch or SHA. Remove only on explicit request.

# Repo work

## Scope

- Use the requested checkout or starting worktree. Preserve existing checkout, index and branch targets.
- Follow [linked worktrees](worktree.md) when requested or isolation is needed to preserve work or inspect another revision.
- Verify repo, path, status and branch. Read applicable instructions, task runner and toolchain guidance. Work in the verified checkout.

## Verification

- For every behavior-changing bug fix, add or reuse a regression test. Verify it fails for the defect before the fix and passes afterward.
- Only if no stable test seam exists, explain why and verify the fix another way.
- For other changes, prefer a small behavior test before implementation.
- After semantic edits, run focused checks for changed code and directly affected dependents. Leave repo-wide validation to CI.
- Run checks in the parent, prerequisites first. Use `agg checku` for batches of independent, noninteractive checks in one working directory.
- Wait for completion. Inspect failures, warnings and skips. Retain full logs and surface only relevant excerpts.
- Required checks must succeed without skips. Apply repository and language-specific warning policies. Incomplete checks never pass.
- Reuse running checks and valid results while inputs and environment remain unchanged. Semantic edits invalidate affected results. Formatting alone needs no rerun.

## Format and inspect

- For Rust edits, follow [Rust verification](rust/verification.md) before checks. Formatting covers all uncommitted Rust files in the worktree.
- For other files, format after checks, only for authorized edits or explicit formatting requests. Scope to affected files or packages. Format repo-wide only when required or scoped formatting is unavailable.
- Inspect the final diff for correctness, scope, complexity, stale comments, missing tests and instruction compliance. Simplify where appropriate.

# Repo work

## Establish scope

1. Use the requested repository or checkout. Default to the session’s starting worktree. Preserve existing checkout, index, and branch targets.
2. Select a sibling for an explicit request, an opening line of `sibling`, or a skill’s isolation rule. Use the [sibling worktree guide](sibling-worktree.md) for setup or reuse, including Git lookups. Reuse the verified session sibling for the same task.
3. Verify the repository, path, status, and branch. Before creating a sibling, read the repo guidance needed for naming and resolve the exact base SHA from the request, skill, or target repo’s mainline, in that order. Clarify conflicts or dependencies on another checkout’s local state before creating it.
4. Use the verified checkout path for task reads, edits, and checks. Read applicable repo `AGENTS.md` files and relevant contributor, task-runner, and toolchain guidance.

## Verify affected behavior

Prefer a small behavior test before implementation when a stable test seam exists.

After semantic edits, run focused tests, lint, builds, or purpose-built checks for changed code and directly affected dependents. Do not run repo-wide validation locally; CI owns broader validation. Replace overly broad commands with focused equivalents.

A check passes only when its exact command finishes successfully and satisfies the required gate. Warnings alone do not fail a successful command unless repo rules or the required gate reject them. Skipped required checks, timeouts, and environment failures do not pass. Never claim a replacement command proves the original command passed.

Run routine checks in the parent. Batch independent checks for the same workdir in one process. Use a background session for slow batches and wait through completion. Run prerequisites before dependent checks. Reuse running checks and valid results for unchanged inputs and environment. Later non-format edits invalidate affected results.

For logged batches of noninteractive checks that need no stdin, run `agg run-checks <writable-log-directory> '<JSON array of argv arrays>'` from the check workdir. Use an existing log directory and keep each command argument separate. Wait on the running session for each check's completed receipt. Read a running log only to answer a specific diagnostic question. If `agg run-checks` is unavailable, use the execution tool and record each exact command, completion status, exit code, and log or captured output. Inspect logs for applicable warnings, skips, and failure details before accepting results. Keep full logs available and surface only decision-relevant excerpts.

## Format and inspect

Use a formatter that writes files only after making authorized edits or when the request or invoked skill explicitly authorizes formatting. Run applicable checks first. Format affected Rust packages; for other languages, use the repo-wide formatter. Formatter-only output needs no check rerun. Required formatter changes outside touched files are in scope; preserve unrelated non-format changes. Do not add manual cleanup to formatter output.

Before reporting completion, inspect the final diff and touched files for scope, behavior, stale comments, missing tests, and instruction compliance. Revisit functions edited by the current task and simplify dense control flow within its authorized scope.

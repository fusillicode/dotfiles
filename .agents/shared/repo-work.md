# Repo work

## Establish scope

1. Use the requested repository or checkout. Default to the session’s starting worktree. Preserve existing checkout, index, and branch targets.
2. Select a sibling for an explicit request, an opening line of `sibling`, or a skill’s isolation rule. Use the [sibling worktree guide](sibling-worktree.md) for sibling setup, including Git lookups. Reuse the verified session sibling for the same task.
3. Verify the repository, path, status, and branch. Before creating a sibling, read the repo guidance needed for naming and resolve the exact base SHA from the request, skill, or target repo’s mainline, in that order. Clarify conflicts or dependencies on another checkout’s local state before creating it.
4. Use the verified checkout path for task reads, edits, and checks. Read applicable repo `AGENTS.md` files and relevant contributor, task-runner, and toolchain guidance.

## Write readable code

Prefer a small behavior test before implementation when a stable test seam exists.

Separate logical steps with blank lines. Avoid dense expressions.

Structure tests as Arrange, Act, Assert, with blank lines between setup, the operation, and assertions. Keep the operation distinct from assertions when practical. Add section comments only for complex tests. Do not invent setup or intermediate variables solely to fill each section.

## Verify affected behavior

After semantic edits, run focused tests, lint, builds, or purpose-built checks for changed code and directly affected dependents. Do not run repo-wide validation locally; CI owns broader validation. Replace overly broad commands with focused equivalents.

A check passes only when its exact command finishes successfully and satisfies the required gate. Warnings alone do not fail a successful command unless repo rules or the required gate reject them. Skipped required checks, timeouts, and environment failures do not pass. Never claim a replacement command proves the original command passed.

Wait for existing long-running checks; never start duplicate builds merely to obtain output. Reuse results only while relevant inputs and the environment remain unchanged. Later non-format edits invalidate affected results.

For Rust, use the repo's pinned toolchain and compatible commands. Never substitute a newer installed toolchain. Follow repo lint rules; use the personal lint baseline only when the repo specifies no lint rules. Apply the Rust guides at the triggers in the personal `AGENTS.md`.

## Format and inspect

After checks, format affected Rust packages; for other languages, use the repo-wide formatter. Formatter-only output needs no check rerun. Required formatter changes outside touched files are in scope; preserve unrelated non-format changes. Do not add manual cleanup to formatter output.

Before reporting completion, inspect the final diff and touched files for scope, behavior, stale comments, missing tests, and instruction compliance.

Keep routine reads quiet or bounded. Preserve complete errors, exit status, and diagnostic context; widen output only when needed.

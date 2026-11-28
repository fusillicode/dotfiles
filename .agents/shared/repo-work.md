# Repo work

Use the personal `AGENTS.md` source directory for guide paths. Apply this guide at its listed trigger or when a skill calls it.

## Establish scope

1. Verify the repo, working directory, status, branch, and base. Read guidance needed to select or create the worktree.
2. Default to the session's starting Git worktree. Preserve existing checkout, index, or branch targets. Follow skill-specific isolation and base rules.

   A session sibling requires a clear opening request for a new sibling workspace or worktree, such as “Implement PAY-42 in a sibling workspace,” or a first line of exactly `sibling`. If the task targets another checkout's local state, clarify the target before creating a sibling. Otherwise, create it once on a fresh task branch from mainline before task-specific repo reads, even for read-only tasks. Reuse it throughout the session.

   For each sibling, specify its path and exact base commit, plus a fresh task branch for branch-based implementation. Ask if the base is materially ambiguous. If the creation tool lacks a required input, use `git worktree add` with `-b <task-branch>` for branch-based work. Verify path, `HEAD`, and branch before use.

   Record the session sibling's absolute path and branch in the conversation. Use that path explicitly for task reads, edits, and checks. On resume, recover both from the conversation or worktree metadata and verify them. Ask if the sibling cannot be identified unambiguously.
3. From the verified worktree, read applicable repo `AGENTS.md` files and relevant contributor, task-runner, and toolchain guidance. Do not preload unrelated documents.
4. Prefer a small behavior test before implementation when a stable test seam exists.

## Write readable code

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

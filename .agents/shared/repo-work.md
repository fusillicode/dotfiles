# Repo work

Use the personal `AGENTS.md` source directory for guide paths. Apply this guide at its listed trigger or when a skill calls it.

## Establish scope

1. Verify the repo, working directory, status, branch, and base. Read guidance needed to select or create the worktree.
2. Use the requested repository. If none is specified, default to the session's starting Git worktree. Preserve existing checkout, index, or branch targets. Follow skill-specific isolation and base rules.

   A session sibling requires a clear opening request for a new sibling workspace or worktree, such as “Implement PAY-42 in a sibling workspace,” or a first line of exactly `sibling`. If the task targets another checkout's local state, clarify the target before creating a sibling. Otherwise, create it once on a fresh task branch from mainline before task-specific repo reads, even for read-only tasks. Reuse it throughout the session.

   For sibling setup, clear inherited repository-local Git variables listed by `git rev-parse --local-env-vars` in the subprocess environment for lookup, creation, and verification.

   Unless given an exact destination, place the sibling beside the verified main checkout. If the target’s `--absolute-git-dir` equals its canonical Git common directory, use `git rev-parse --show-toplevel`, or the Git directory for a bare repo. From a linked worktree, read the first NUL-delimited `worktree` field from `git -C <target-checkout> worktree list --porcelain -z`. Verify the listed root is the main checkout root or bare repository and shares the target’s Git common directory. If you cannot verify that root, ask for an exact destination.

   Bind creation to the target repository, absolute destination, and exact base commit. Ask if the base is materially ambiguous. For branch-based work, specify a fresh task branch. If the creation tool lacks a required input, use `git -C <target-checkout> worktree add` with `-b <task-branch>` for branch-based work. Before use, verify path, `HEAD`, branch, and that the canonical Git common directory (`git rev-parse --path-format=absolute --git-common-dir`) matches the target’s.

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

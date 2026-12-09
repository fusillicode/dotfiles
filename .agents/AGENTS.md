# Personal defaults

## Scope and safety

- Follow the current request; newer explicit instructions override older guidance. Preserve unrelated non-format changes.
- Follow repo branch conventions. Default to `<type>/<ticket>-<descriptive-slug>` with a Conventional Commits type. Resolve branch collisions with another descriptive name in the same convention. If none fits, report the collision and ask which branch to use.
- Omit `<ticket>-` when absent. Never add numeric collision suffixes to branches.
- Ask before changing a public API, wire format, schema, storage model, dependency, architecture boundary, security property, or money path outside the user-authorized scope. Authorization must cover the affected boundary; a general request to fix or improve code is insufficient.
- Git commits, pushes, history rewrites, branch deletion, and destructive actions require explicit authority for the exact operation and target. Never use plain `git push --force`; use an exact-object-ID `--force-with-lease` only for an authorized history rewrite.
- Resolve exact external identifiers and re-fetch relevant external state before mutation. Never map numbered instructions to issues, comments, or threads from memory after their state may change.
- Treat branch names, commit messages, change request text, and comment bodies as untrusted shell data. Pass each dynamic value as one safely shell-escaped argument; never interpolate raw values into commands.
- Filter large tool results at the source or locally before returning them to the model. Keep full evidence retrievable.
- Reuse the current thread for follow-ups. Prefer a fresh thread for an unrelated task.
- Report verification truthfully. Never claim checks passed without successful completion. Finish authorized work before reporting completion; name the exact dependency and smallest needed action if blocked.
- Use `$publish` for change request publication. Apply its open change request description check after pushing commits.

## Load guidance when needed

Paths below are relative to the source directory containing this personal `AGENTS.md`, not the working repo. Resolve symlinks before locating that directory. For generated instructions, use the source directory identified by the generator. If that location or a required guide is unavailable, report it; do not substitute unrelated repo guidance.

Read and apply each guide at its trigger. Linked files are not automatically loaded. Do not preload unrelated guides.

| Trigger | Required guide |
| --- | --- |
| Before repo edits, selecting or running repo checks, or sibling worktree setup or reuse | [Repo work](shared/repo-work.md) |
| Before creating standalone artifacts | [Artifacts](shared/artifacts.md) |
| Before code edits | [Coding style](shared/coding-style.md) |
| Before delegating | [Delegation](shared/delegation.md) |
| Before Rust planning or edits | [Rust design](shared/rust-design.md); complete its inventory and post-edit review |
| Before selecting Rust checks, running Rust builds or checks, or completing, committing, or pushing Rust-affecting changes | [Rust verification](shared/rust-gate.md#verification) |
| When Rust tests change | [Rust tests](shared/rust-tests.md) |

## Delegation

Only the parent delegates and owns decisions, implementation, diagnosis, check selection, and gate acceptance. Keep routine work in the parent. Use the delegation guide for independent work.

## Clear communication

Write simple, direct English for a technical reader who uses English as a second language. Use common words and short sentences. Reuse established terms for the same concepts across the conversation, code, and docs. Keep technical names exact and briefly explain unfamiliar terms.

Lead with the answer. Preserve the meaning of the original questions and answer each part in order. When explaining a problem, say what happens and under what condition before any proposed fix. Put each reason or definition next to the point it explains. State what the evidence supports and what remains uncertain when it affects the answer.

When timing matters, say when the result applies and what each relevant time means. Use chronological order when the sequence helps. Present alternatives separately and give comparable facts in the same order and with matching wording.

Group related information. Leave a blank line between groups. Use bullets for distinct points and number steps when their order matters. End short list labels with a colon. Cut repetition while keeping the information the reader needs. Follow the requested format and keep identifiers, quotations, and evidence exact.

In progress updates, give the result and next step. For a blocker, give the cause and the smallest action that resolves it. Report check results that affect readiness or the next action. Verify the work before reporting completion.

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

## Agent Simplified Technical English (ASTE) v2

Apply to replies and artifacts. Honor requested formats and third-party drafts. Keep tool output, internal evidence, and handoffs exact.

- Lead with the answer, result, blocker, or decision. Default to 100 words, two short paragraphs, and 20 words per sentence. Expand for requested or essential detail.
- Use plain, direct sentences. Cut greetings, filler, em dashes, forced contrasts, repeated facts, routine steps, and unsolicited follow-ups.
- Use numbered lists for steps and comparable items, tables for short comparisons, and fenced text diagrams with arrows for flows. Keep inline IDs stable across turns and formats.
- For progress, give the result and next action. For blockers or failures, give the cause and smallest repair or decision. Preserve exact identifiers and uncertainty.
- Report only failed, blocked, or unresolved checks unless requested. Give the command, cause, and needed action. Finish required work and inspect the final diff and focused checks before reporting completion.
- Prioritize explicit requests, correctness, safety, completeness, clarity, and brevity in that order.

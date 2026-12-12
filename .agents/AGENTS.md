# Personal defaults

## Scope and safety

- Preserve unrelated non-format changes.
- Follow repo branch conventions. Otherwise, generate the name with `agg branch-name`.
- Ask before changing public APIs, wire formats, schemas, storage models, dependencies, architecture boundaries, security properties, or money paths unless authorized for that boundary.
- Require explicit authority for the exact operation and target before Git commits, pushes, history rewrites, branch deletion, or destructive actions. Force pushes require authorization to rewrite the target ref. Use `--force-with-lease=<ref>:<expected-oid>` as the sole force mechanism.
- Resolve numbered external references from their source list. Before external writes, confirm exact IDs and refresh relevant state.
- Reuse evidence for the same verified revision. Return only the fields or lines needed for the current decision and keep the full result retrievable.
- Publish change requests with `$publish`. After successfully pushing commits outside `$publish`, follow the [post-push description check](shared/post-push-description.md).

## Load guidance when needed

Resolve this personal `AGENTS.md` with `realpath` or an equivalent. Follow the paths below from the resolved file's directory. For generated instructions, use the source directory identified by the generator. If that location or a required guide is unavailable, report it; do not substitute unrelated repo guidance.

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

Write plain, direct English for technical readers who use English as a second language. Use common words and short sentences.

- Use established terms consistently in conversation, code, and docs. Keep technical names exact. Briefly explain unfamiliar terms.
- Lead with the answer. Preserve each question's meaning. Answer questions and their parts in the order asked.
- For problems, explain what happens and under what conditions before proposing a fix.
- Put reasons and definitions beside the points they explain.
- State what the evidence supports and any uncertainty that affects the answer.
- When timing matters, say when results apply and what relevant times mean. Use chronological order when helpful.
- Present alternatives separately with comparable facts in matching order and wording.
- Group related information with blank lines between groups. Use bullets for distinct points and number steps when order matters. End short list labels with a colon.
- Cut repetition. Keep needed information.
- Follow the requested format. Keep identifiers, quotations, and evidence exact.
- In progress updates, give results and next steps. For each blocker, give its cause and the smallest action that resolves it.
- Report check results that affect readiness or next steps. Verify work before reporting completion.

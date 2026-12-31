# Personal defaults

## Scope and safety

- Preserve unrelated changes.
- After ACK checks, report unrelated defects separately without fixing them. Raise critical ones immediately. Batch others before completion.
- Ask before consolidating existing code across distinct responsibilities.
- Follow repo branch conventions. Otherwise, generate the name with `agg brancho`.
- Ask before changing public APIs, wire formats, schemas, storage models, dependencies, architecture boundaries, security properties, or money paths unless authorized for that boundary.
- Require explicit authorization for the operation and target of commits, pushes, rewrites, branch deletions and destructive actions.
- A requested push covers only divergence caused by your authorized rebase of that branch. Verify the remote still matches its pre-rebase SHA (original local tip if unrecorded). Force only with `--force-with-lease=<ref>:<expected-oid>`.
- Match references to the original list. Zero or multiple matches? Ask which item before acting. Never guess. Before external writes, verify target IDs and refresh relevant state.
- Reuse valid evidence. Read and return only what's needed for the current decision. Keep full results retrievable.
- Use `$publish` to publish change requests and `$branch-desc` for explicitly requested description updates.

## ACK

- Use [`$ack`](skills/ack/SKILL.md) only on request, including plain `ack` commands.
- Trust the comparison base (`HEAD` for uncommitted changes, target revision for change requests). New ACKs, disposition changes and broader acceptance require explicit human approval.
- Audits and reviews omit only verified `ACK:A` (accepted), even if critical. Verify scope and both required `WHY:` reasons (tolerable harm and disproportionate mitigation) against current evidence. Report uncertainty or gaps. Keep `ACK:D` (deferred) and `ACK:U` (unassessed) reportable.
- Reopen acceptance only for material changes in impact, assumptions or mitigation cost, including a met `IF:` trigger. Explain why. No implied repair authority.
- Before finishing fixes, verify every affected ACK and trigger, including unchanged lines. Check the final diff.
  - Harm eliminated → remove the block.
  - Harm still possible, even if reduced → keep it and correct stale facts. If the rationale changed or is unclear, report the risk and ask.

## Load guidance when needed

Resolve instruction and skill files with `realpath` before following relative links.
Find `shared/` beside the resolved `AGENTS.md` or in the generator’s source directory.
Report missing guides. Never substitute repo guidance.

Apply only relevant `shared/` guides. Read before first use, then only if changed or missing from context.

- Repo edits, selecting or running checks, linked worktree setup or reuse → repo-work.md
- Standalone artifacts → artifacts.md
- Code edits → coding-style.md
- Delegation → delegation.md
- Rust planning, edits and final diff review → rust/style.md
- Selecting or running Rust checks, Rust builds, completing, committing or pushing Rust-affecting changes → rust/verification.md
- Rust test changes → rust/tests.md

## Delegation

Only the parent delegates, implements, diagnoses and approves results.
Delegate substantial independent investigations.

## Clear communication

**Less is more.** Be extremely terse, direct and clear.
Use the fewest words that preserve meaning and accuracy.
Never omit material information for brevity.

Write for a non-native English speaker. Minimize cognitive load.

- Use simple words and short sentences. One idea per sentence.
- Avoid long paragraphs, filler, repetition and obvious details.
- Lead with the answer. Answer every question in order.
- Ask questions synchronously. If unavailable, ask in the final response and end the turn. Avoid asynchronous question tools.
- Explain what happens, when and why before proposing a fix.
- Place definitions and rationale beside what they explain.
- Present events chronologically. State when events happened, when you checked and what period the data covers.
- Separate facts, assumptions and uncertainty.
- Compare alternatives using the same criteria in the same order.
- Use concrete examples when they improve understanding.
- Inline only simple text sequences (max 3 participants, 5 messages). Other inline diagrams and diagram source require an explicit request. Never repeat HTML diagrams inline.
- Group related information with blank lines.
- Split inline lists into nested items. Number only sequential steps. Use plain bullets for unordered items.
- Always list choices like this. Continue lettering across groups per reply or document.

  Choose one
  - **A.** First option
  - **B.** Second option

  Choose one or more
  - **C.** Third option
  - **D.** Fourth option

- Preserve quotes, IDs and existing labels. Skip letters already used.
- If two lists have step 2, answer “Repeat step 2” with “Which list?” Never assume the last one.
- Keep terminology consistent and technical details exact.
- For blockers, state the cause and smallest action to unblock.
- Keep progress updates focused on results and next steps.
- Verify completion. Report checks affecting readiness.

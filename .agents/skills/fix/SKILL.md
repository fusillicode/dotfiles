---
name: fix
description: Repair findings from the immediately preceding or supplied audit. Use for `$fix`.
---

# Fix Audit Findings

Use a supplied audit result, else the immediately preceding audit. Ask for one if neither exists. A supplied audit must include `Scope`; ask if it does not. Do not use this skill for unrelated fixes.

`$fix` and `$fix all` select only `[Fix]` findings. If none qualify, say so and stop. `$fix A1 A3` selects named findings, including `[Skip]` when explicitly named. A `[Decide]` finding requires the user's choice before editing. Prefer supplied blocks.

Treat A# as guidance. Use `Scope` to revalidate each selected finding immediately before editing. Mark a finding `stale` or `disproved` when its location, scenario, or risk no longer applies. Do not force a fix.

Apply explicit user decisions within their authorized scope. Ask and stop if the behavior to preserve is unclear, or if material effects or changes to a declared boundary exceed the user's authorization. Choose the smallest repair that preserves all other behavior and unrelated non-format user changes.

## Workflow

Handle one finding at a time. Complete focused proof before the next finding.

1. Read guidance. Resolve the repository, branch, diff, target files, and A# finding. Read callers, tests, and contracts when the edit can affect them.
2. Revalidate `Issue` and any supplied `Trigger`, `Preserve`, and `Verify`. Establish the behavior to preserve and the check to run before editing. Reproduce when practical. Otherwise record why and use code evidence and an available focused check.
3. Make the smallest fix that keeps the required behavior and unrelated non-format user changes. Add or update a regression test when stable.
4. Run focused proof. Repair failures. If a finding remains failing or is blocked, report it and stop. Record `fixed`, `stale`, `disproved`, or `blocked`.
5. Revalidate remaining findings only when the edit can affect them.

Delegate long-running or multi-command proof execution to `check_runner` with exact commands and a writable log directory. Keep check selection, repairs, and gate acceptance in the parent. Reuse valid results while relevant inputs and environment remain unchanged.

After all selected findings, cover changed code and affected dependents with valid focused results; run only missing or invalidated checks. Then format per AGENTS.md and inspect the final diff. Claim a pass only when its exact focused command succeeds. Formatter-only changes do not require rerunning focused checks.

## Output

Report each selected finding in order:

```markdown
A1: fixed
```

For a finding not changed, use `stale`, `disproved`, or `blocked` and state the code evidence or exact blocker. Use `Trigger` and `Verify` for unresolved checks only.

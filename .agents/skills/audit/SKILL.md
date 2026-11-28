---
name: audit
description: Read-only audit of current local changes with stable A# findings. Use for `$audit` or a top-level `audit` request.
---

# Audit

Audit is read-only. Do not apply findings.

## Method

1. Resolve the target diff or named change. Read guidance and changed files. Read callers, tests, config, and contracts when the diff can affect them.
2. Map intended and preserved behavior. Trace changed paths and relevant success, error, fallback, retry, cancellation, and compatibility paths.
3. Select lenses from the diff's semantic impact. Use `logic` for behavior or policy, `rust` for Rust source or build changes, `test` for tests or stable test contracts, `perf` for hot paths or resource changes, `arch` for API, dependency, storage, or boundary changes, and `docs` for guidance or documentation. Keep small or overlapping traces in the parent. Delegate substantial independent evidence collection in bounded read-only packages, grouping lenses that need the same evidence. Give each worker only the relevant diff, files, and context.
4. Check only the applicable risk areas, including correctness, security, data loss, concurrency, performance, architecture, tests, and docs.
5. Confirm or disprove each candidate with a location, realistic scenario, and code evidence. Run focused read-only checks when useful.
6. For a non-trivial diff, or when a finding suggests another risk, make a short second pass for a different applicable failure class.

For `deep`, trace each applicable lens further and use the same reporting criteria.

## Recommendations

Report every confirmed finding. Weigh the trigger in supported use, the consequence, and the smallest safe repair's complexity, maintenance, and regression risks. Consider existing recovery and accepted trade-offs. Rare failures can warrant action when the consequence is serious.

- `[Fix]` when the benefit justifies a concrete repair within scope.
- `[Skip]` when keeping the behavior is preferable to repairing it.
- `[Decide]` when a material risk requires a choice about behavior, guarantees, or scope.

## Output

Start with `Scope: <audited local diff or named change>`.

Use one block per finding. Keep each field to one short sentence. Avoid repeating facts. Include priority in the header only when it helps order repairs.

```markdown
A1 [Fix] relative/path.rs:123

Issue: <wrong behavior and evidence>
Impact: <consequence in supported use>
Preserve: <behavior or contract that must still hold after the fix>
Fix: <small repair direction>
Verify: <focused test or check and expected result>
```

Always include `Issue` and `Impact`. Add `Trigger` when the issue alone leaves the conditions for failure unclear.

- `[Fix]` includes `Preserve`, `Fix`, and `Verify`. Add `Why` when the trade-off needs explanation.
- `[Skip]` includes `Why` with the reason to keep the behavior.
- `[Decide]` includes `Decision` with the exact question and the key trade-off between the options.

Report concrete unresolved risks separately with the missing evidence.

In the `Next:` footer, recommend `$fix all` or `$fix <id>` when there are `[Fix]` findings. Include any outstanding decisions and missing evidence, even when recommending a fix. Use `Next: done` only when no action remains.

If no confirmed or concrete unresolved issue remains, output:

```markdown
All good.
Next: done
```

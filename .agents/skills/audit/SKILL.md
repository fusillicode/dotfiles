---
name: audit
description: Read-only audit of local changes with stable A# findings. Use for `$audit` or requests to audit changes or verify prior audit findings.
---

# Audit

Audit is read-only. Do not apply findings.

## Scope

Review the full current change within the requested scope. `Again` carries forward the previous scope and depth for the same target. Honor explicit scope and depth changes. If the prior audit is unavailable, review the current requested scope and report the gap. Record the reviewed baseline in session, including in-scope untracked or generated state.

After fixes, revalidate prior findings within scope and look for missed issues and regressions across the current change, including affected callers, tests, and parallel paths. Reuse evidence only while its inputs and environment remain unchanged.

## Method

1. Resolve the target diff or named change. Read guidance and relevant diff hunks. Read callers, tests, config, and contracts when the diff can affect them.
2. Map intended and preserved behavior. Trace changed paths and relevant success, error, fallback, retry, cancellation, and compatibility paths.
3. Select lenses from the diff's semantic impact. Use `logic` for behavior or policy, `rust` for Rust source or build changes, `test` for tests or stable test contracts, `perf` for hot paths or resource changes, `arch` for API, dependency, storage, or boundary changes, and `docs` for guidance or documentation. Keep small or overlapping traces in the parent. Delegate substantial independent evidence collection in bounded read-only packages, grouping lenses that need the same evidence. Give each worker only the relevant diff, files, and context.
4. Check only the applicable risk areas, including correctness, security, data loss, concurrency, performance, architecture, tests, and docs.
5. Confirm or disprove each candidate with a location, realistic scenario, and code evidence. Run focused read-only checks when useful.
6. For a non-trivial diff, or when a finding suggests another risk, make a short second pass for a different applicable failure class.

Use standard depth unless `deep` is requested or carried forward. For `deep`, trace each applicable lens further and use the same reporting criteria.

## Recommendations

Report every confirmed finding. Weigh the trigger in supported use, the consequence, and the smallest safe repair's complexity, maintenance, and regression risks. Consider existing recovery and accepted trade-offs. Rare failures can warrant action when the consequence is serious.

- `[Fix]` when the benefit justifies a concrete repair within scope.
- `[Skip]` when keeping the behavior is preferable to repairing it.
- `[Decide]` for a user choice about desired behavior, guarantees, or scope.

## Output

Start with `Scope: <audited target>`. Use `A1 [Fix] path:line` headings. Add priority only to help order repairs. Use short `Label: text` fields. Include `Issue` and `Impact`, plus `Trigger` when needed.

If missing evidence prevents confirming a defect in supported use, report the concrete risk only under `Unresolved risks` with the evidence needed. Give confirmed defects an ID and note unknown exposure in `Impact`.

On re-audit, map prior findings to IDs before writing. Keep surviving IDs. Start new IDs above the highest known prior ID. If A2 survives and A4 was fixed, keep A2 and start at A5.

- `[Fix]` adds `Preserve`, `Fix`, and `Verify` (check and expected result). Add `Why` when the trade-off needs explanation.
- `[Skip]` adds `Why`.
- `[Decide]` adds `Decision` asking which outcome the user wants and stating the key trade-off.

End each report with one `Next:` footer. Include `$fix <id>` or `$fix all` for any `[Fix]`, plus open decisions and evidence gaps. With no follow-ups, use `Next: done`. With no findings or risks, output only scope, `All good.`, and `Next: done`.

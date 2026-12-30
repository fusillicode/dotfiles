# Findings

Identify target and revision once. Use stable headers:

`ID · priority · category · classification · path:line or discussion`

- Priority only for confirmed outstanding issues. Weigh impact and likelihood independently of repair cost. P0 critical, act now. P1 high, fix before merge. P2 medium, worth fixing. P3 low, minor improvement.
- Choose one primary category by root cause: `logic`, `security`, `data`, `concurrency`, `error`, `compat`, `perf`, `arch`, `test`, `quality`, `docs`.

Use terse labeled lines. Ground every verdict in evidence.

- Put Impact before Issue on separate lines when both apply. Add Fix for proposed repairs.
- Only for outstanding, reproducible issues, end with Repro: how to trigger the issue and what fails today.
- Evidence separately only for additional proof. Trigger only for non-obvious conditions.
- Preserve when a plausible fix risks existing behavior. Trade-off only for material consequences.
- Decision for required choices. Unknown for missing evidence.

Omit unused fields. Add next steps only for new actionable information. Never recap. If coverage is complete with no findings or open risks, report only target, revision and `No findings.`

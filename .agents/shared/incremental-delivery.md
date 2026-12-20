# Incremental delivery

Separate work by completion criteria where applicable.

- Implementation — one cohesive, reviewable MR per ticket by default. Target under 1,000 additions including tests. Check the base before splitting. Justify larger changes when splitting adds complexity or risk.
- Operations — isolate access, configuration, infrastructure and external prerequisites. Specify readiness checks.
- Staging — require completed implementation and operations. Immediately before enabling, verify the running build contains all required changes. If stale or uncertain, stay disabled. Then enable in staging, test end to end and verify existing behavior.

Allow parallel work and stacked MRs. Distinguish hard blockers from one prescribed merge order. Each successive merge must remain safe indefinitely.

Keep new features dormant until staging activation. Preserve existing behavior at each merge. Plan repository checks, direct component tests, disabled-path regressions and relevant compatibility and rollback checks with expected results.

Change existing behavior early only to fix a bug or prevent unsafe activation. During the dive explain the exact change and its safety with the feature off. Obtain explicit approval. Include independent before and after checks in the prerequisite ticket.

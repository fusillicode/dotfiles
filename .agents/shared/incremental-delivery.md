# Incremental delivery

- Prefer small, cohesive changes that remain safe at every intermediate step.
- Default to one reviewable MR per ticket. Target under 1,000 additions including tests. Check the base before splitting. Justify larger changes when splitting adds complexity or risk.
- Allow parallel work and stacked MRs. Distinguish hard blockers from merge order.
- Preserve existing behavior unless a change is intended. Account for existing callers, data and in-flight work.
- Introduce transitional mechanisms only when their protection justifies their complexity.
- Identify external prerequisites and release constraints where they affect implementation or verification.
- When a change depends on another component, plan how to verify the required version is running before relying on it.
- Plan required repo checks and direct component tests. Where relevant, cover compatibility, behavior with the feature disabled, rollback and recovery.

Change existing behavior early only to fix a bug or prevent unsafe exposure. Explain the change and obtain approval. Include independent before and after checks.

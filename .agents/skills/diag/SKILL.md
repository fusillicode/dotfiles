---
name: diag
description: Read-only diagnosis of production failures, regressions or unexpected behavior.
---

1. Identify symptom, service, environment, UTC window and available identifiers.
2. All telemetry collection requires `telemetrist`. Request the smallest query that distinguishes hypotheses. Keep diagnosis in the parent.
3. Correlate evidence by identifier. Timing alone cannot establish causation.
4. Seek evidence against the leading hypothesis and test credible alternatives before concluding.

## Report

Lead with the verified root cause or strongest hypothesis. State when the cause is unknown. Always label Confidence:

- High — direct causal evidence.
- Medium — strong support with an unverified causal link.
- Low — limited or inconclusive evidence.

Give scope and decisive evidence. Separate observations from inferences. Link sources when available. Redact secrets and unnecessary customer data.

Include impact, unknowns, ruled-out alternatives and the next read-only check only when material.

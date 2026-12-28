# Implementation dives

Follow [incremental delivery](../../shared/incremental-delivery.md). Record evidence and conclusions alongside relevant decisions for each check or explain why it does not apply.

1. Existing patterns and justified deviations
2. Reuse, simplification and alternatives
3. External guarantees and prerequisites
4. Failures, retries, concurrency and recovery
5. Existing callers, data and in-flight work
6. Intermediate merge safety and release constraints affecting implementation
7. Observable checks for each outcome

Require explicit approval of prerequisite behavior changes before readiness. Run a separate adversarial review alongside executability. Challenge all seven checks, including intermediate states.

## Breakdown after readiness

Under Slices propose a numbered breakdown with type, outcome, exclusions, blockers, merge position, size estimate and verification per item. Ask for approval of the exact proposal. Stay ready while waiting. Record explicit assent and date beside the breakdown. A direct yes suffices for one unambiguous proposal. Only after approval hand off to `$slice`. Never draft tickets during the interview.

- Material plan change or unresolved architecture at any stage → restore `State: exploring`, record why and invalidate approvals and derived tickets. Resolve, repeat both reviews within the round limit and renew breakdown approval.
- Split or order alone changes → recheck affected merge states and renew approval before proceeding.

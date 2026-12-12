# Post-push description check

Look up open change requests by source repository and pushed branch. If none exist, the check is complete. Require exactly one match. Limit the lookup output to its repository-scoped ID, open state, source SHA, target ref and SHA, and description. Verify the source SHA matches the pushed commit and check the description using the [description guide](change-desc.md).

An authorized push for the current request also authorizes editing only that change request's description. If stale or materially incomplete:

1. Re-fetch by exact ID. Compare open state, source SHA, target ref and SHA, and description with the drafting snapshot. If anything changed, repeat the applicable checks and rebuild the draft, or stop before writing.
2. Submit only the description field. Re-fetch by exact ID to confirm the saved text matches the draft and the source and target SHAs match the checked diff.

Complete the check once the description is verified as accurate. If verification or editing is blocked, report the exact blocker.

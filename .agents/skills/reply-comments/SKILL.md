---
name: reply-comments
description: Draft or post replies in code review threads.
---

- Reuse verified thread and comment IDs. Fetch missing context.
- Start replies to reviewer agents with their native mention (exact `@username` where supported).
- Link relevant evidence directly. Prefer exact code lines, discussions, tickets and messages. Fall back to the closest verified reference.

Before posting:

1. Refresh the original thread. Verify the comment and author.
2. For assessed comments, refresh both refs, SHAs and the merge base. Reassess affected findings on comment edits, retargeting (even at the same SHA), source ref or SHA changes, or a new merge base.
   - If only the target SHA changed, recheck only the thread’s [ACKs](../../AGENTS.md#ack) against the new target. Update the reply if the assessment changes.
3. Recheck local evidence for any claim about unpublished changes.
4. Verify URLs. Post only as authorized in the original thread. Resolve only when requested and supported.

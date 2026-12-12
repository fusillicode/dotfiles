---
name: reply-comments
description: Draft or post replies in code review threads on merge or pull requests, including replies to reviewer agents.
---

1. Reuse verified thread and comment IDs. Fetch the thread when context is missing or before posting. Verify the target comment and author. Before posting an assessment-based reply, compare the current comment text and source and target SHAs with the assessment. Reassess affected findings if they changed.
2. Start replies to reviewer agents with the author’s platform-native mention, using their exact plain-text `@username` where supported.
3. For exact diff links, batch lookups by verified revision and use the host's line permalinks. If a permalink is unavailable, cite the verified commit, path, and line and report the gap.
4. Post only as authorized in the original thread. Resolve only when requested and supported.

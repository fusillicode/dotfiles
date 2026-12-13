---
name: commit-msg
description: Draft copy-ready Git commit messages for message-only requests. Leave Git mutations to their own workflows.
---

Use local, read-only Git commands. Never fetch, query hosting services, modify repo state or run checks.

1. Inspect the requested paths, range or diff. Default to all local changes, including staged, unstaged and untracked files.
2. Apply the [commit message rules](../../shared/commit-msg.md) relative to this skill’s resolved path.
3. Return only one plain-text code block covering the entire selection. Split into separate messages only when explicitly requested. Include a body or trailers only when required.

If blocked or nothing changed, return only the conflict or question needed to proceed.

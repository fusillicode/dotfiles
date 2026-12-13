# Delegation

- Split substantial independent questions. Keep one question together across repos.
- Start every new worker with `fork_turns="none"`. Reuse it for related follow-ups on the same baseline. Independent reviews always need a new worker.
- Respect effective permissions. Read-only instructions cannot guarantee isolation. Never change permissions without authorization.

Select the role explicitly. Supply only relevant constraints, success criteria, evidence needs and these inputs:

| Role | Required inputs |
| --- | --- |
| `reviewer` | Audit: repo root, scope, baseline and requirements. Readiness: brief path and task only. |
| `code_reader` | Absolute repo roots, question. Default to the working tree unless a revision is requested. |
| `mr_collector` | Host, project, MR, mode, applicable `note_id` or `discussion_id` |
| `ci_collector` | Project and MR, branch, commit, run or job reference |
| `telemetrist` | Question, service, environment, UTC window, preferred backend if known |

If the role or fresh context is unavailable:

- Optional delegation: do the work in the parent.
- Required delegation: report missing coverage. Continue independent work without substituting the parent or claiming completion.

Require status (complete, partial or blocked), baseline, result, evidence and limits. Preserve required exact text and diagnostics. Reuse valid evidence.

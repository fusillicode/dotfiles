# Standalone artifacts

- Create files with `agg arty` from the initial worktree or starting directory. Use `--dir` only for a requested directory. Include `--ticket` when known with `--kind`.
- Use `--path` for exact user-requested paths and new files inside an existing dive. If blocked, ask for another path. Never silently relocate.

## Dive directories

- Pipe the new brief to `agg arty --kind dive --slug <topic> --folder` with a short kebab-case topic. Add `--ticket <key>` when known. Use the printed path. Keep the directory name stable.
- Keep generated files inside that directory. Link between them relative to the referring file. Never link to local files outside it.
- Use canonical remote URLs for repositories, documents, tickets and MRs. Pin code evidence to a commit and relevant lines. If unavailable, summarize the evidence and flag the missing source. Recheck freshness on resume.

# Standalone artifacts

Use the parent of the initial Git worktree root, or the initial working directory when outside Git. Honor exact user paths. Request sandbox approval when needed. If the destination remains unwritable or an exact path is occupied, report the blocker and ask for an exact alternate path. Never fall back inside the workspace, including `target/`.

Create new files with `agg artifact create` (`--help` for usage). Use generated names with the task’s ticket key when known. Use `--path` only for an exact user-requested path.

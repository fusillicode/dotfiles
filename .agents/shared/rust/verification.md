# Rust verification

Conflict-free rebases rely on CI. Apply these checks to conflict resolutions and independent edits.

Follow [repo work](../repo-work.md) for all Rust-affecting inputs, including docs, manifests, locks, scripts, generated code and config.

## Environment

- Respect repo configuration and pinned toolchains. Use the local default only when unpinned.
- Isolate Cargo build directories per worktree. Use `kache` for cache reuse.
- Use repo lint rules exclusively when defined in configuration, guidance or check commands. Otherwise apply [fallback lints](fallback-lints.md). Never change repo config to enforce personal lints.

## Checks

Use `frs rsl` for formatting. Every write ends with rustfmt and blank-lines. Exclude intentionally unformatted fixtures and unrelated changes. Skip empty file lists.

1. Before checks, run `frs rsl --new` if all new Rust files in the worktree are in scope. Otherwise pass explicit new files with `frs rsl -- <files>`. Include new tests.
2. Target affected packages and direct dependents with explicit package and target selectors. Use default features unless optional features are affected. Justify broader coverage by impact.
3. Prefer focused Clippy and tests. Add checks or builds only for distinct coverage.
4. Test every semantic change and new invariant at the narrowest stable seam. Select targets before name filters and require matching tests to run and pass. Only ordinary non-doc comment changes are exempt.
5. Before final diff review, run `frs rsl --rules blank-lines -- <edited .rs files>`, including new files. Check semantic grouping and test phases manually.

Before completion, commit or push, require passing checks on final inputs and successful required formatting. Block new warnings. Report and allow only verified pre-existing, unrelated warnings. Never waive a failed command.

# Rust gate

## Source style

Apply when changing Rust code. `MUST`, `DO NOT`, `Never`, and `Do not` are hard requirements. Other imperatives are defaults.

Rust code MUST follow the [shared coding style](coding-style.md) requirements to use the clearest correct form and write multi-step logic as distinct steps.

### Naming defaults

When the repo has no established convention, use `Type::new` for ordinary constructors and names like `with_capacity` for variants. Use `name()` and `name_mut()` for accessors and `is_empty()`-style names for predicates. For conversion methods, use `as_*` for cheap borrowed views, `to_*` for other nonconsuming conversions, and `into_*` for consuming conversions.

### Production code

1. For new modules, use the Rust 2024 file layout: `name.rs` and `name/child.rs`; DO NOT create `mod.rs`. DO NOT rename existing modules solely for this rule.
2. DO NOT introduce `unsafe`, `unwrap`, or `expect` in production code. An `unsafe` exception requires recorded repository or user authority plus a comment stating the safety invariant.
3. MUST use clear iterators, correct ownership and borrowing, and early returns with `?` where applicable. MUST infer lifetimes unless explicit names improve API/clarity. MUST borrow when ownership is unnecessary; use `Cow<'_, T>` when both paths matter. MUST avoid unnecessary clones; document non-obvious trade-offs.
4. Use narrow bounds. MUST use `where` clauses for complex or multi-bound constraints; keep simple bounds inline. MUST return `impl Iterator` or `impl Future` when the concrete type is an implementation detail. Keep internal types private unless the API requires exposure.

### Control flow

Default to at most two levels of nesting. Use inline conditionals for simple cases, and blocks, guards, `?`, or `let ... else` for more involved paths. Keep match arms single-purpose. Extract arms with branching, multiple effects, or a second task. Use phases such as validation, derivation, effects, and return where they clarify the function.

Enum `match` expressions MUST cover every known variant explicitly. Group variants with `|` when they share behavior. Catch-all arms MUST be limited to open value domains or compiler-required fallbacks, such as external `#[non_exhaustive]` enums.

## Verification

Apply to Rust builds and checks, and changes to Rust source, documentation comments, Cargo manifests and lockfiles, build scripts, generated Rust, Rust configuration, and other Rust-affecting workspace inputs. Use [Repo work](repo-work.md) for shared verification, formatting, and final diff review.

Repository lint rules are authoritative. Use the [fallback lint baseline](rust-fallback-lints.md) only when the repository specifies no lint rules in configuration, guidance, or check commands. Do not supplement repository lint rules with personal lint flags. Respect repository toolchain and compatibility constraints and report conflicts. DO NOT change repository lint config to enforce the personal baseline.

Before the first compilation in each Git worktree, check Cargo overrides and resolve symlinks. Keep Cargo target and intermediate build directories separate per worktree. Use `kache` for cache reuse.

1. Map task changes to affected Rust packages, targets, features, and behavior tests. Read the relevant Rust configuration.
2. Use the repository-selected toolchain, configuration, and compatible commands. Without a pin, use the local default and record `rustc -Vv` and `cargo -V`. Never substitute a newer toolchain for a pinned one or import a toolchain or configuration from another repository.
3. Use explicit `-p` and target selectors (e.g. `--lib`, `--bin <name>`, `--test <name>`). Broader targets/features (`--all-targets`, `--all-features`), matrices, or release builds require a concrete impact reason. If scope remains unclear, report a blocker; DO NOT guess.
4. Select test targets before name filters; filters narrow execution, not compilation. Require matching tests. Omit tests only for ordinary non-documentation-comment-only edits.
5. DO NOT add check/build commands when successful lint/tests already provide equivalent compilation coverage.
6. For formatter edits authorized under Repo work, use a scoped repository formatter command, else `cargo fmt -p <package>` for each affected package. Failure blocks completion.
7. Before commit, push, or completion, require a valid passing result for each required focused check on the final affected inputs. A successful rerun of the exact check can satisfy the gate after an earlier failure. Record earlier failures and how they were resolved or shown to be unrelated. Any unresolved failure that affects the change blocks the gate. Pass means the exact command exits 0 without warnings or skips. Timeouts, missing components, and environment failures fail.

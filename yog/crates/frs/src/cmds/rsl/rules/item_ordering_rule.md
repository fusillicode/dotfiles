Group types with their implementations and place private helpers after a caller.

## Why

Reading the caller first gives context for its helpers. The rule orders each
file, inline module and inherent implementation separately.

- Start with extern crates, imports, external module declarations, global assembly,
  constants and statics, then type aliases and the remaining definitions.
- Keep a type beside its inherent implementations, then its trait implementations.
  Prefer wider visibility first within a group. Keep mutually recursive helpers together.
- Within a section, place a shared private helper after the first public caller
  in source order. If no caller is public, use the first caller. Other callers
  can appear after the helper.
- Put test functions after ordinary definitions in production code. Inside
  `#[cfg(test)]` modules and their children, put tests before helper functions.
  The rule recognizes attribute path segments such as `test`, `rstest` and
  underscore-separated names containing the word `test`. File names matching
  `tests.rs`, `test_*.rs`, `*_test.rs` or `*_tests.rs` select test ordering.
- Put inline modules last in alphabetical order, with `tests` at the end.
  Attached comments and attributes move with the declaration.

## Before

```rust
fn helper() {}

pub fn run() {
    helper();
}
```

## After

```rust
pub fn run() {
    helper();
}

fn helper() {}
```

## What stays unchanged

- Trait implementation bodies and ties that require no reordering. Rustfmt handles
  ordering among imports and among external module declarations.
- Macro definitions, imports and uses can constrain movement to preserve name resolution.
  If ordering constraints conflict, the rule skips the affected scope and records the conflict.

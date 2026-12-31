Group types with their implementations and place private helpers after a caller.

## Why

Read a module from its public operations down to their implementation.
A caller shows why a private helper exists before the reader reaches its
body. Keeping a type beside its implementations also puts its data and the
operations on that data in one place.

In a test module, the tests play the same role as public operations.
They show the behavior under test before the details of fixture setup.

## How it works

The rule orders each file, inline module and inherent implementation separately.

- Start with extern crates, imports, external module declarations, global assembly,
  constants and statics, then type aliases and the remaining definitions.
- Keep a type beside its inherent implementations, then its trait implementations.
  Prefer wider visibility first within a group. Keep mutually recursive helpers together.
- Within a section, place a shared private helper after the first public caller
  in source order. If no caller is public, use the first caller. Other callers
  can appear after the helper. The rule infers calls from syntax and only
  considers names unique in the current scope. It does not expand macros.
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

Flatten conditional branches into early returns.

## Why

Move exits next to their conditions so the remaining work needs less nesting.
Keep short choices between simple values compact.

## How it works

The rule removes an else after a return. It introduces new returns only at
the end of a function, method, block closure or async block. When adding
returns, it preserves branch order for both `if/else` and `else if` chains.
The final `else` becomes the fallback.

The same `else { return; }` has two different effects depending on what follows.

- At the end of the body, falling through already exits. The rule removes
  the redundant `else` and keeps the original condition. This also applies
  inside a final block, an `if` without an `else` or a `match` arm when
  every enclosing block ends there. A block used directly as the value
  of `return` also exits when it falls through. A trailing local function
  declaration does not count as work.
- When more code follows, the return prevents that code from running.
  Only here can the rule invert a standalone condition to put the existing
  return first. In `guarded` below, both `check()` and `finish()` still run
  only when `a` is true.

Conditions can use field access and method calls such as
`self.enabled && text.contains("rust")` when the rule keeps the condition
as written. The rule skips the outer conditional when its condition uses
explicit generic arguments on a method or path, or a qualified path such
as `<T as Trait>::FLAG`. Functions inside const arguments remain eligible
for their own rewrites.

The compiler resolves the binding before inverting a condition. Boolean
literals, bool parameters and locals with an explicit bool type are eligible.
The name must have a single declaration in the body, even across `#[cfg]` branches.
A macro can shadow a parameter. An inferred local such as
`let ready = Default::default();` stays unchanged because negating the
condition can remove the type constraint it needs.

RSL needs a compilable Cargo target. It checks only code compiled in the
selected configuration, so a normal build skips inline `#[cfg(test)]` modules.
For a file used by multiple targets,
each known target and module placement must agree on each edit. Missing
coverage leaves the file without early-return edits.

A final if let matching Some against a local can become let ... else.
This requires Rust 1.65 or newer. The rule does
not check the project's declared minimum Rust version.

Moving a call out of a branch into the body's final expression can change
when Rust drops temporaries. This includes constructor calls such as
`Err(MyError::Invalid)` in `validate` below.

For this change, RSL must find at least one Cargo target that uses the file.
Every target in each workspace RSL identifies as an owner must use edition
2024. Even an apparently unrelated older target in that workspace blocks
the change. Calls in `return f();` or `f();` keep their statement boundary
and do not require edition 2024.

An unresolved `include!` can load a file from another workspace. If any
discovered workspace contains both a pre-2024 target and an unresolved
include, RSL skips this change for every file in the run. This applies
even to a computed path such as `include!(concat!("child", ".rs"))`.
Other early-return rewrites remain available.

RSL recognizes direct calls to `include!`, `std::include!` and
`core::include!`. It does not resolve aliases such as
`use std::include as embed;` or `use std as s;`. It can also miss includes
invoked through another macro or from a workspace it never discovers.
If an older consumer loads the file this way, keep the original conditional.
Drop order can change even when `cargo check` passes.

## Before

```rust
enum MyError {
    Invalid,
}
fn check() {}
fn finish() {}
fn terminal(a: bool) {
    if a { check(); } else { return; }
}

fn guarded(a: bool) {
    if a { check(); } else { return; }
    finish();
}

fn validate(valid: bool) -> Result<i32, MyError> {
    if valid {
        Ok(42)
    } else {
        Err(MyError::Invalid)
    }
}
```

## After

```rust
enum MyError {
    Invalid,
}
fn check() {}
fn finish() {}
fn terminal(a: bool) {
    if a {
        check();
    }
}

fn guarded(a: bool) {
    if !a {
        return;
    }

    check();

    finish();
}

fn validate(valid: bool) -> Result<i32, MyError> {
    if valid {
        return Ok(42);
    }

    Err(MyError::Invalid)
}
```

## What stays unchanged

Each source arm must contain one supported statement, value or nested
conditional. Comments, attributes, bindings in arms, computed pattern inputs
and nested calls in branch values prevent rewriting the whole tree. Markers such as `//`
inside string literals and the `#` in raw identifiers are safe.
Value rewrites require explicit outputs. Besides scalar, Option and Result
outputs, the rule supports concrete `Self` and `Option<Self>` with values
such as `Self::First`, `Some(Self::First)` and `None`. A two-way choice
between plain variants stays compact. Longer chains can become early returns.
Custom errors in Ok/Err pairs must be
plain typed parameters or variants such as MyError::Invalid. The rule skips
generic types, including a trait's implicit `Self` and type parameters
inherited by closures. A parameter named `i32` still counts as generic.

In an implementation, `Self` is generic when the target type uses an
implementation parameter. For example, `impl<E> Trait for E` makes `Self`
generic, while `impl<E> Trait<E> for Error` keeps `Self` concrete.
An anonymous lifetime in `impl Wrapper<'_>` also makes `Self` generic.
The rule treats `'r#a` and `'a` as the same lifetime.

The rule adds a bare `return;` after a call only for unit functions or
explicit `()` outputs. For inferred closure and async block outputs, it
keeps the original statement in a block such as `return { work(); };`.
This lets Rust infer the result even when the call never returns.

## Checking the rewrite

Use `frs rsl --rules early-return --mode report --verbose` to preview
available and skipped edits. After writing, run `cargo check` and test
the affected paths.

The rule cannot tell whether a function returns `!` (never returns).
For such calls, the added `return` in `return f();` or `f(); return;`
is unreachable. This preserves runtime behavior but can trigger
`unreachable_code`. Rust warns by default and rejects the rewrite
when the project denies this lint or all warnings.

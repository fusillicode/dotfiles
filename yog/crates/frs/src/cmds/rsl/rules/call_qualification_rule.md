Call functions through their module and local functions by name.

## Why

A bare call like `read_to_string()` looks like a local helper. Writing
`fs::read_to_string()` tells the reader which module provides it without
a trip to the imports. The module also distinguishes common verbs such as
`open` or `read` when several modules use them.

## How it works

Dylint resolves each call in the selected Cargo target. For a function
in the current module, the rule shortens `self::helper()`
to `helper()` when both names resolve to the same function. A parameter
named `helper`, for example, would make that change unsafe.

For an imported function, the rule can reuse or add a module import,
qualify the call and remove the unused function import.

Dylint also resolves calls in modules with glob
imports or child modules in other files. For example, with `use api::*;`,
it can change `lookup()` to `api::lookup()` even when `lookup` is a
re-export. It keeps the glob when another item still needs it.
Files outside a compilable target are reported as incomplete.

## Before

```rust
use std::fs::read_to_string;

fn load() {
    let _ = read_to_string("notes.txt");
}
```

## After

```rust
use std::fs;

fn load() {
    let _ = fs::read_to_string("notes.txt");
}
```

## What stays unchanged

- Method calls and calls through local bindings. A shadowed local function keeps its qualifier.
- A call through a glob stays bare if the compiler cannot confirm another
  non-function use of that glob.
- A function passed as a value can keep its import and its calls unchanged.
- Conditional calls or imports, ambiguous paths, conflicting module names
  and comments in an import can block the rewrite.

Import items such as types and use their short names.

## Why

In a signature like `fn load(path: PathBuf)`, the type name tells the
reader what the function takes. Repeating `std::path::` at each use makes
the signature longer without adding much information. For a common name
like `Result`, the qualifier in `io::Result` helps distinguish it from
other result types.

## How it works

The rule asks the compiler which item a path names. It reuses an unambiguous
import of that item, including one from a glob, re-export or module alias. It prefers
the original name when available and can reuse a single named alias. If
several aliases exist without the original name, the path stays qualified.
The rule skips import reuse when either path has a conditional re-export
or the current module contains a `use` gated by `cfg` or `cfg_attr`.
Another configuration could bind the same name to a different item.

Function and block bindings protect paths in their own scopes. A generic
parameter named `PathBuf` in one function still allows another function to use
the imported type. Before adding an import, the rule also checks child
modules for names they could pick up through `use super::*`, including in
inline test modules. An unavailable child file prevents new imports.

When needed, the rule adds an import. It can shorten `std::path::PathBuf::new()` even
when the call is the only use of `PathBuf`. It runs when `frs rsl` can check the
selected Cargo target with the pinned nightly and the personal Dylint library.

## Before

```rust
fn load(path: std::path::PathBuf) {}
```

## After

```rust
use std::path::PathBuf;
fn load(path: PathBuf) {}
```

## What stays unchanged

- Common names such as `Result`, `Error`, `Option`, `String` and `Vec` keep their qualifiers.
- Paths inside attributes or macros and paths starting with `::`, `crate::` or
  `super::`. When `path-anchoring` rewrites a path to start with `crate::`,
  `item-qualification` leaves that path qualified.
- Ordinary function calls belong to `call-qualification`.
- The rule avoids name conflicts and new imports of known traits, which could
  change method lookup. This includes importing a constant or static that
  would also bring a same-named trait into scope.
- It reserves names introduced by item macros. A block
  containing a statement macro or a local glob can hide bindings, so paths
  inside that block stay qualified.
- An item with `#[cfg]` or `#[cfg_attr]` can reuse an existing import or one
  needed by unconditional code. It cannot introduce an import in the enclosing
  module on its own. A conditional module such as `#[cfg(test)] mod tests`
  has its own scope, so the rule can add imports inside it when Cargo compiles it.

Import items such as types and use their short names.

## Why

In a signature like `fn load(path: PathBuf)`, the type name tells the
reader what the function takes. Repeating `std::path::` at each use makes
the signature longer without adding much information. For a common name
like `Result`, the qualifier in `io::Result` helps distinguish it from
other result types.

## How it works

The rule looks for the first capitalized name after a module prefix.
It reuses a matching import or adds one. A return type of `std::path::PathBuf`
gives the rule enough evidence to shorten both the return type and a call
to `std::path::PathBuf::new()` in the body. The call alone leaves open
whether `PathBuf` names a type or a module.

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
  change method lookup.
- An item with `#[cfg]` or `#[cfg_attr]` can reuse an existing import or one
  needed by unconditional code. It cannot introduce an import in the enclosing
  module on its own. A conditional module such as `#[cfg(test)] mod tests`
  has its own scope, so the rule can add imports inside it.

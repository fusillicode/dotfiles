Import items such as types and use their short names.

## Why

A single import keeps long paths out of signatures and expressions. The rule
looks for the first capitalized name after a module prefix. It reuses a
matching import or adds one. It can also shorten the type prefix of an
associated path when it can identify the type.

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
- Ordinary function calls belong to `call-qualification`. To add an import for
  `external::Factory` in `external::Factory::make()`, the rule needs evidence
  that `Factory` names a type.
- The rule avoids name conflicts and new imports of known traits, which could
  change method lookup.
- An item with `#[cfg]` or `#[cfg_attr]` can reuse an existing import or one
  needed by unconditional code. It cannot introduce an import in the enclosing
  module on its own. A conditional module such as `#[cfg(test)] mod tests`
  has its own scope, so the rule can add imports inside it.

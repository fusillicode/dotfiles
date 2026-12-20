Remove unnecessary import aliases and update references to the original name.

## Why

Using one name for an item makes it easier to follow its uses back to the definition.
In a grouped import such as `std::fmt::{self as formatting, Debug}`, the
original name of `self` is `fmt`.
When `call-qualification` is also enabled in write mode, the rules plan import
and call changes together so a removed alias leaves no stale call sites.

## Before

```rust
use std::path::PathBuf as FilePath;

fn load(path: FilePath) {}
```

## After

```rust
use std::path::PathBuf;

fn load(path: PathBuf) {}
```

## What stays unchanged

- Re-exports that change the public name, imports with `#[cfg]` or `#[cfg_attr]`,
  and `as _`. An attribute such as `#[allow(unused_imports)]` alone does not block removal.
- Aliases needed to avoid collisions or shadowing, and aliases whose uses cannot be resolved safely.
- The rule skips modules with external submodules. References in other modules,
  macros or attributes, including quoted names, can prevent removal. Comments
  inside the alias suffix also block it.

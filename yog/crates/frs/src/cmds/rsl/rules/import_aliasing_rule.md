Remove unnecessary import aliases and update references to the original name.

## Why

A reader looking for uses of `PathBuf` can miss every signature that calls
it `FilePath`. Using the original name makes text searches work across
modules and saves the reader from learning a second name for the same item.

## How it works

The rule removes `as Name` and updates references that resolve to that
import. For `std::fmt::{self as formatting, Debug}`, the original name of
`self` is `fmt`, so `formatting::Result` becomes `fmt::Result`.

In write mode, `call-qualification` can remove the last use of a function
alias by qualifying a call. When both rules are enabled, they plan those
edits together. Report mode evaluates each rule independently.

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
- The rule skips modules with external submodules. References in other
  modules and comments inside the alias suffix can also block removal.
- A macro or attribute can interpret a quoted name as code. The rule keeps
  aliases mentioned there. An ordinary string literal does not block removal.

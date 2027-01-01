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
alias by qualifying a call. RSL rechecks the file before removing aliases.
Report mode evaluates each rule against the original code.

Dylint checks private import aliases such as
`use std::path::PathBuf as Location;` alongside a glob import or external
child module. It checks that every use refers to the same item and that
the original name is free. Files outside a compilable target
are reported as incomplete.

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
  and `as _`. Other attributed imports are also left alone.
- Aliases needed to avoid collisions or shadowing, and aliases whose uses cannot be resolved safely.
- References in child modules, an unavailable child file or comments
  inside the alias suffix can block removal.
- A macro or attribute can interpret a quoted name as code. Names in macro or attribute tokens can block a rewrite. An ordinary string literal does not block removal.

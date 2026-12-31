Replace self:: and super:: prefixes with paths from the crate root.

## Why

To read `super::super::Config`, you first have to locate the current
module and count two levels up. A path from `crate::` gives the same
reference point in every file. Moving the code that uses the path to a
different module also leaves the destination clear.

## How it works

The rule finds the current module from the file and any enclosing inline
modules. For paths and imports, `self::` starts there and each `super::`
moves up one level. Inside `crate::settings::ui`, for example,
`super::Config` becomes `crate::settings::Config`.

The rule also handles explicit paths in visibility restrictions such as
`pub(in super::super)`. Shorthand `pub(super)` has no `in` path to rewrite.

The file below is the crate root.

## Before

```rust
struct Config;

mod settings {
    use super::Config;
}
```

## After

```rust
struct Config;

mod settings {
    use crate::Config;
}
```

## What stays unchanged

- A private `use super::*;` inside `#[cfg(test)] mod tests` or its nested modules.
- Absolute paths, `Self` and the value `self`.
- Tokens inside macros or attributes, comments in the prefix and grouped prefixes
  that would leave a relative parent path inside the group.
- A path that goes above the crate root or lacks a known module location. If several
  modules share a file, they must agree on the replacement.

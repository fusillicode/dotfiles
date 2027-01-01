Replace self:: and super:: prefixes with paths from the crate root.

## Why

To read `super::super::Config`, you first have to locate the current
module and count two levels up. A path from `crate::` gives the same
reference point in every file. Moving the code that uses the path to a
different module also leaves the destination clear.

## How it works

The rule uses the compiler's active syntax tree to find the enclosing module.
It requires a compilable Cargo target with the pinned nightly. For paths and
imports, `self::` starts in that module and each `super::`
moves up one level. Inside `crate::settings::ui`, for example,
`super::Config` becomes `crate::settings::Config`.

The rule also handles explicit paths in visibility restrictions such as
`pub(in super::super)`. Shorthand `pub(super)` has no `in` path to rewrite.

The file below is the root of a Cargo library target.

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

- A private `use super::*;` inside a `tests` module or its descendants in a test target.
- Absolute paths, `Self` and the value `self`.
- Tokens inside macros or attributes and grouped prefixes
  that would leave a relative parent path inside the group.
- Inactive code and paths that refer to block-local modules.
- Paths in shared files unless every known module placement and Cargo target
  agrees on the replacement.

The lint skips prefixes that contain comments. In write mode, rustfmt can
remove comments between path segments.

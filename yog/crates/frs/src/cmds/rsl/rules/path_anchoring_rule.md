Replace self:: and super:: prefixes with paths from the crate root.

## Why

A path starting at `crate::` names the same module regardless of where you read it.
The rule uses the file's module location and any enclosing inline modules to
resolve paths and imports, including repeated `super::` prefixes.

In this example the file is the crate root.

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

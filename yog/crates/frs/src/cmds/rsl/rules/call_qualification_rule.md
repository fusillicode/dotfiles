Call functions through their module and local functions by name.

## Why

A short module name identifies where a function comes from without repeating
the full path. A function defined in the current module can be called directly
when its name is visible. The rule can add a module import and remove a direct
function import that is no longer needed.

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
- The rule keeps a function import if another reference still needs it, for example a function passed as a value.
- Ambiguous paths, conditional bindings, conflicting module names and comments in an import
  can block the rewrite. In write mode, enabling `import-aliasing` also coordinates alias changes.

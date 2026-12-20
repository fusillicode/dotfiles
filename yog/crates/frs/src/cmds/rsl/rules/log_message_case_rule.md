Capitalize literal log messages in trace!, debug!, info!, warn! and error!.

## Why

Consistent capitalization makes log messages easier to scan while field names
and values keep their original spelling.

The rule matches the final macro name, including qualified calls. It scans
comma- or semicolon-separated arguments for the first standalone literal or
macro expression. It uppercases a lowercase initial character in a string or
a `format!` template, including Unicode. An escaped initial character can
cause the literal to be re-escaped.

## Before

```rust
fn log(id: u64) {
    tracing::warn!(user_id = %id, "payment failed");
}
```

## After

```rust
fn log(id: u64) {
    tracing::warn!(user_id = %id, "Payment failed");
}
```

## What stays unchanged

- Named fields, targets and arguments after the selected message.
- Empty messages and strings starting with a placeholder, space, punctuation or uppercase letter.
- A variable alone supplies no literal. A macro such as `concat!` stops the search without a rewrite.
  The rule uses syntax alone, so a later standalone string can be selected after a variable.

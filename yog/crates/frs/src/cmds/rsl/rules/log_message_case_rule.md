Capitalize literal log messages in trace!, debug!, info!, warn! and error!.

## Why

A log line mixes a human-readable message with metadata. A consistent
opening capital helps readers scan the messages. Field names and values
may be used in queries, so their spelling matters.

## How it works

The last name in the macro path determines the match, so `tracing::warn!`
and `log::warn!` both count. Unlike an error macro, a log macro can put
fields before the message.

The rule scans arguments separated by top-level commas or semicolons.
It stops at the first standalone literal or macro call. If that is a string
or a `format!` with a literal template, it uppercases a lowercase first
character using Unicode casing. It reads the written tokens before macro
expansion in Cargo targets that compile.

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
- Raw-string delimiters and the spelling of escapes outside the initial character.
- Empty messages and strings starting with a placeholder, space, punctuation or uppercase letter.
- A variable alone supplies no literal. A macro such as `concat!` stops the search without a rewrite.
  The rule uses syntax alone, so a later standalone string can be selected after a variable.

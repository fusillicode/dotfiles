Use private or plain pub in every selected file.

## Why

Keep visibility simple. Remove `pub(self)` and `pub(in self)` because both mean
private. Replace other restrictions with `pub`, even on existing declarations.

This can expand public APIs, change macro inputs or break compilation. For example, `pub use` cannot
re-export a crate-private item outside its crate. Preview changes with
`frs rsl --rules visibility --mode report --verbose` and check the build afterward.

## Before

```rust
pub(self) fn helper() {}
pub(crate) struct Record {
    pub(super) value: u8,
}
```

## After

```rust
fn helper() {}
pub struct Record {
    pub value: u8,
}
```

## What stays unchanged

Private and plain `pub` declarations stay as written. The rule skips macro bodies
and invocation tokens. Under derives or unknown attributes, the rule still
widens non-self restrictions to `pub`. It leaves `pub(self)` and `pub(in self)`
for manual review because macros can depend on explicit visibility. Each such
violation prints one line and causes exit status 1, including in report mode.

Use private or plain pub in every selected file.

## Why

Use one spelling for items private to their module and one for items shared
beyond it. A reader can see that distinction without working out which
ancestor `pub(super)` or `pub(in ...)` refers to.

## How it works

The rule checks the whole selected file, including unchanged declarations.
It removes `pub(self)` and `pub(in self)` because both already mean private.
It widens every other restriction to `pub`. The enclosing modules still
limit which paths are accessible.

Widening can expand a public API, change macro inputs or break a build.
For example, changing `pub(crate) use` to `pub use` fails if the imported
item is only visible within the crate. Preview with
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
and invocation tokens.

A derive or unknown attribute on a declaration or an enclosing item can
make explicit visibility significant to a macro. The rule keeps `pub(self)`
and `pub(in self)` in those cases and still widens other restrictions.
Each case needing manual review prints a violation and causes exit status 1,
even in report mode without `--verbose`.

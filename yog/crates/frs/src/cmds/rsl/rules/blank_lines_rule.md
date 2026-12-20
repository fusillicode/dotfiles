Separate assertion groups, multiline statements, final expressions and imports before modules.

## Why

A blank line makes it easier to see where setup ends and checks begin.
Consecutive assertions read as a single group, even when one spans several lines.

The rule adds space on both sides of a group. It recognizes standalone
`assert!`, `assert_*!` and their `debug_` variants, plus functions and methods
named `assert_*`. Qualified paths and outer `?`, `.await` and `.await?` count too.

It also separates multiline statements from their neighbors and puts space
before a block's final expression, final `return` or final macro without a
semicolon. It separates a `use` immediately followed by a `mod`. Leading
comments stay with the next statement. Trailing comments stay on their line.

## Before

```rust
fn check() {
    let output = run();
    assert_success(&output);
    assert!(output.ready);
    record(output);
}
```

## After

```rust
fn check() {
    let output = run();

    assert_success(&output);
    assert!(output.ready);

    record(output);
}
```

## What stays unchanged

- This rule never removes existing blank lines or splits a line. It runs after rustfmt in write mode.
- It adds no space between consecutive assertions or between match arms. It still formats blocks inside arms.
- A call inside a binding or another call does not start an assertion group.

Separate assertion groups, multiline statements, final expressions and imports before modules.

## Why

In a test, a gap before the assertions separates the action from the checks.
Keeping consecutive assertions together shows which checks describe the
same result. A gap after them makes the next action easy to spot.

In other blocks, spacing helps a reader find the result after a long
statement. At module scope, it separates names brought into scope by
`use` from modules declared with `mod`.

## How it works

The rule adds a blank line between an assertion group and each neighboring
statement. It recognizes standalone
`assert!`, `assert_*!` and their `debug_` variants, plus functions and methods
named `assert_*`. Qualified paths and outer `?`, `.await` and `.await?` count too.

It also adds a blank line in these places.

- Around multiline statements, except between consecutive assertions.
- Before a block's final expression or macro without a semicolon, or a
  final `return` with or without a semicolon.
- Between a `use` and an immediately following `mod`, including inside a block.

Leading comments stay with the next statement. Trailing comments stay on their line.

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

Capitalize literal error messages in #[error], report!, bail! and anyhow!.

## Why

An error can appear on its own in a CLI or a log. Give it the same opening
capital whether it comes from an error type or a macro. The caller can then
display the message as written.

## How it works

In `#[error(...)]`, the first token must be a string literal. For `report!`,
`bail!` and `anyhow!`, only the first argument can supply the message.
For example, in `bail!("{}", "missing file")`, the second string is data.

The rule matches the last name in a macro path, so `anyhow::bail!` counts.
It looks through references, parentheses and ordinary block tails for a string or a
`format!` template. It uppercases only a lowercase first character, using
Unicode casing. It reads the written tokens before macro expansion in Cargo
targets that compile.

## Before

```rust
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("could not load {path}")]
    Load { path: String },
}
```

## After

```rust
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("Could not load {path}")]
    Load { path: String },
}
```

## What stays unchanged

- Transparent errors, computed messages and calls such as `expect` or `context`.
- Empty strings and messages starting with a placeholder, space, punctuation or uppercase letter.
- Format arguments, placeholders, raw-string delimiters and the spelling of
  escapes outside the initial character.

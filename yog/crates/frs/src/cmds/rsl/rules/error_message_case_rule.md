Capitalize literal error messages in #[error], report!, bail! and anyhow!.

## Why

Consistent capitalization makes errors easier to scan in logs.

The rule checks the first token of `#[error(...)]` and the first argument of
`report!`, `bail!` and `anyhow!`, including qualified macro names. It uppercases
a lowercase initial character, including Unicode. In macro arguments it also
recognizes `format!` templates, references, parentheses and block tail expressions.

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
- Format arguments and placeholders. An escaped initial character can cause the literal to be re-escaped.

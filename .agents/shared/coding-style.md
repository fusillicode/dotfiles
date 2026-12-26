# Coding style

Choose the clearest correct form for an unfamiliar reader.

## Naming

- Reuse established terms for the same concept. Distinguish different concepts.
- Name values by their meaning and operations by their actual behavior.
- Before finishing, check new and changed names at their use sites against
  the implementation and nearby vocabulary. What could a reader wrongly
  infer? Fix misleading names and missing distinctions.
- Prefer the shortest name that preserves those distinctions.

## Structure

- Give functions one purpose. Keep cohesive logic together. Extract for clarity or reuse. Avoid trivial forwarding wrappers.
- Prefer direct expressions and concise chains. Name intermediate values or conditions only when they clarify intent.
- Separate validation, complex transformations and side effects into distinct steps with blank lines.
- Comments and internal docs explain non-obvious intent, constraints, invariants or trade-offs. Never restate code.

## Tests

Use Arrange, Act, Assert even for simple tests. Separate phases with blank lines. Execute the operation under test before assertions. Keep observations and matchers inside assertions.

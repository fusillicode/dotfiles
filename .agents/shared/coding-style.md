# Coding style

Choose the clearest correct form for an unfamiliar reader.

## Naming

- Use the shortest name that fully communicates intent. Every word must add meaning.
- Use established domain terms consistently and precise verbs for operations.
- Avoid vague names, obscure abbreviations and context already clear from the receiver or scope.

## Structure

- Give functions one purpose. Keep cohesive logic together. Extract for clarity or reuse. Avoid trivial forwarding wrappers.
- Prefer direct expressions and concise chains. Name intermediate values or conditions only when they clarify intent.
- Separate validation, complex transformations and side effects into distinct steps with blank lines.
- Comments and internal docs explain non-obvious intent, constraints, invariants or trade-offs. Never restate code.

## Tests

Use Arrange, Act, Assert even for simple tests. Separate phases with blank lines. Execute the operation under test before assertions. Keep observations and matchers inside assertions.

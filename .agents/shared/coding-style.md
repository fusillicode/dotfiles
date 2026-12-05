# Coding style

Use the clearest correct form for an unfamiliar reader.

- **Names.** Use established repository terms for domain concepts. Name intermediate values when they clarify domain data, validation, ownership, or effects.
- **Function names.** Use specific verbs for operations. Nouns suit simple accessors and value fixtures. Follow existing repo patterns for constructor and conversion names.
- **Functions.** Give each function one purpose. Separate logical steps with blank lines.
- **Control flow.** Keep the main path easy to follow. Use simple chains for straightforward operations. Write multi-step transformations, validation, and effects as distinct steps. Name non-obvious conditions.
- **Comments.** Explain intent, constraints, and trade-offs the code cannot express clearly.
- **Tests.** Use Arrange, Act, Assert with blank lines between sections. Keep the operation distinct from assertions when practical. Keep setup and intermediate values purposeful. Reserve section comments for complex tests.

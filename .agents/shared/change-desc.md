# Change request descriptions

- Read repo guidance but ignore description templates.
- Review the full diff and commits from merge base to verified source SHA. Use the verified target SHA.
- Preserve material risks and rollout constraints. Correct stale claims and omissions.

Use only these headings in order, each with a numbered list:

```markdown
# Why

1. <problem, rationale or material trade-off>

# What

1. <behavior, interface or key design change introduced by this diff>
```

- Use terse phrases. Grammar is optional. Strip articles and implementation details when meaning survives.
- Remove workflow metadata (stack, merge status), title repetition, ticket references, verification claims and results.

# Change request descriptions

- Read repo guidance but ignore description templates.
- Review the full diff and commits from merge base to verified source SHA. Use the verified target SHA.
- Preserve accurate context. Correct stale claims and material omissions.

Use only these headings in order, each with a numbered list:

```markdown
# Why

1. <problem, rationale or material trade-off>

# What

1. <behavior, interface or key design change>
```

- Keep only what affects review, including material risks and rollout constraints.
- Use terse phrases. Grammar is optional. Strip articles and implementation details when meaning survives.
- Omit title repetition, ticket references, verification claims and results.

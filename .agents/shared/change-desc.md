# Change request descriptions

- Read repo guidance but ignore description templates.
- Review the full diff and commits from merge base to verified source SHA. Use the verified target SHA.
- Preserve material risks and rollout constraints. Correct stale claims and omissions.

Use only these headings in order, each with a numbered list:

```markdown
# Why

1. <problem, rationale or material trade-off>

# Impact

1. <who is affected, previous → new behavior, required action if any>

# What

1. <high-level change to how the system works>
```

- Omit `# Impact` only if no customer-visible behavior changes. Check defaults, limits, timing, errors and side effects even when interfaces are unchanged.
- List one impact per item in this order. Use only the emoji as a prefix, without a text label.
  1. 🔴 Breaking changes make previously supported usage incompatible.
  2. 🟠 Potentially breaking changes may disrupt existing usage. State when and why.
  3. Compatible changes have no prefix.
- In `# What`, group changes by purpose. Keep only details needed to understand the approach, scope or risk. Never list edits by file or repeat `# Impact`.
- Use terse phrases. Grammar is optional. Strip articles and implementation details when meaning survives.
- Remove workflow metadata (stack, merge status), title repetition, ticket references, verification claims and results.

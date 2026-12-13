# Rust tests

## Coverage

- Test observable behavior through the highest appropriate stable interface. Use unit tests for internal logic, edge cases and failures that higher levels cannot cover efficiently. Avoid redundant coverage.
- Parameterize equivalent scenarios with existing tooling. Keep distinct behaviors separate. Never add dependencies solely for parameterization.

## Conventions

- Prioritize clarity over brevity. Use self-contained names with a verb-led outcome: `test_<subject>_when_<scenario>_<outcome>`. Mandatory repo conventions take precedence.
- Use fully qualified external macros such as `rstest::rstest`. Leave standard macros unqualified unless necessary.
- In unit tests, use `use super::*;` only when referencing parent items.

## Assertions

- Always compare complete values when technically possible. Put actual before expected: `assert_eq!(actual, expected)`.
- Add missing traits for tests only via `#[cfg_attr(test, derive(Debug, PartialEq, Eq))]` where supported.
- If equality is unavailable, compare every field. Use individual assertions for one-offs and a test helper for repeated comparisons. Integration tests cannot use library test-only derives.

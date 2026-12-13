# Rust style

Apply before planning Rust changes and during final diff review. Preserve public contracts and compatibility. Fix relevant violations within scope and explain material exceptions.

## Types and invariants

- Make invalid states unrepresentable wherever types can enforce invariants, including private functions, intermediate values, transitions and stored representations.
- Validate once at the earliest trusted boundary. Carry validated types throughout. Encode correlated values together when separate fields permit invalid combinations.
- Prefer domain types over primitives. Add role-specific types only when they materially prevent misuse.
- Use named enums for behavior switches and booleans for binary facts.
- Give shared domain constants one owner. Keep protocol literals, serialization keys and fixtures inline when clearer.

## Behavior and conversions

- Put behavior and invariants on the owning type. Use free functions for orchestration or when no natural owner exists.
- Use `From` for complete infallible conversions and `TryFrom` for fallible conversions or validation.
- Use named methods for domain operations, contextual transformations and partial projections.

## Naming and layout

Follow repo conventions. Otherwise prefer `name.rs` with `name/child.rs` for new modules and these names:

| Purpose | Convention |
| --- | --- |
| Constructors | `new`, `with_*` |
| Accessors | `name`, `name_mut` |
| Predicates | `is_*`, `has_*`, `can_*` |
| Cheap borrowed views | `as_*` |
| Other non-consuming conversions | `to_*` |
| Consuming conversions | `into_*` |

## Implementation

- Follow repo complexity policies and thresholds. Fix even pre-existing `too_many_lines` and `too_many_arguments` violations in functions you semantically modify. Never suppress either lint. Preserve behavior and ask before crossing authorization boundaries.
- Never use `dbg!`, including in tests.

- Follow [coding style](../coding-style.md). Keep internal types private.
- Never introduce production `unwrap` or `expect`. New `unsafe` requires recorded repo or user authorization and a comment stating the safety invariant.
- Borrow when ownership is unnecessary. Prefer inferred lifetimes. Avoid needless allocations and clones. Use `Cow` only for concrete benefits.
- Keep bounds narrow. Use `where` for multiple or complex bounds, inline otherwise.
- Default to concrete return types. Use `impl Trait` for anonymous or unnecessarily complex types.
- Default to one nesting level, maximum two. Prefer guards, early returns, `?`, `let ... else` and iterator filtering. Extract meaningful operations to avoid deeper nesting.
- Match every known enum variant explicitly. Group shared cases with `|`. Allow catch-alls only for open domains or compiler-required fallbacks.

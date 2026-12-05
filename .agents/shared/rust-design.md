# Rust design gate

Load for Rust source, documentation comments, Cargo manifests/lockfiles, build scripts, generated code, Rust config, or workspace inputs. Apply before planning or editing. Before changing Rust code, read [Rust source style](rust-gate.md#source-style). After semantic edits, apply [Rust verification](rust-gate.md#verification). If tests change, apply [Rust tests](rust-tests.md).

## Authority

Public APIs and the requested compatibility boundary override this gate. Internal improvements MUST stay small and compatible. These are design decisions, not bans: keep current code when contract, clarity, or compatibility requires it; record why.

## Before editing

Scan affected code for eight categories:

- domain types and invariants;
- repeated domain literals, separated from protocol, SQL, serialization, and fixture values;
- free functions whose behavior may belong to a receiver;
- `From` or `TryFrom` conversions;
- correlated parameters and coupled `Option` or boolean fields;
- one-use forwarding wrappers;
- validation that should yield a validated type;
- internal states, intermediate values, or transitions that permit invalid combinations.

Review all categories. Record only new or changed candidates in session: location → owner/invariant → decision, with reasons for kept candidates. Report files require explicit requests.

## Design rules

### Domain values

Name repeated domain literals with one owner: a constant, enum variant, or dedicated type. Keep protocol tokens, SQL, serialization names, and one-off fixtures local when context is clearer. Do not make every string a constant.

### Behavior ownership

Use a method when a type owns behavior, data, or an invariant. Keep free functions for orchestration, multi-owner operations, type-neutral transformations, or work with no natural receiver. Do not turn every free function into a method.

### Conversions

Use `From` for a complete infallible conversion and `TryFrom` for fallible validation or conversion. Keep contextual actions, queries, partial projections, parsing, and named domain operations explicit. Do not disguise context as conversion.

### Related values and wrappers

Use a primitive or plain struct by default. Bundle values that must be valid together in a validated struct, enum variant, newtype, or typestate. Replace a behavior-switching boolean with a named enum or type. Do not add a one-use wrapper that only forwards, renames, or returns one expression. Add or keep an abstraction only when it adds a qualifying benefit: an invariant, misuse prevention, ownership clarity, domain behavior, an API or trait boundary, reuse, or independent testing. Never add an abstraction only to satisfy this gate.

### Invalid states

MUST make invalid states unrepresentable wherever a type can enforce them: public and module APIs, internal functions and methods, intermediate values, state transitions, and stored representations. Validate once at the earliest trusted boundary, then pass the validated type through every internal seam. Do not pass loosely related primitives or independent `Option` or boolean fields when they permit illegal combinations. Do not reparse or rematch the original request downstream.

## Final design review

After semantic edits, revisit all inventory categories using the design rules. Classify each candidate as `fix`, `keep with reason`, or `out of scope`. Record the exact location and reason for new or changed `keep with reason` or `out of scope` decisions in session. Confirm decisions during the repo-work final diff review after formatting. Test changed behavior and new invariants at the narrowest stable seam.

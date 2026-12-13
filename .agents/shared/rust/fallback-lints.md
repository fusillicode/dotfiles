# Fallback Clippy lints

Only when the repo defines no lint rules. Apply groups before individual overrides.

- Warn: `all`, `cargo`, `nursery`, `pedantic`.
- Also warn: `get_unwrap`, `unwrap_in_result`, `panic_in_result_fn`, `unused_result_ok`, `assertions_on_result_states`, `mem_forget`, `multiple_unsafe_ops_per_block`, `unnecessary_safety_doc`, `unnecessary_safety_comment`, `arithmetic_side_effects`, `float_arithmetic`, `lossy_float_literal`, `float_cmp_const`, `rc_mutex`, `allow_attributes`, `allow_attributes_without_reason`, `wildcard_enum_match_arm`, `rc_buffer`, `verbose_file_reads`, `if_then_some_else_none`, `unseparated_literal_suffix`.
- Allow: `must_use_candidate`, `multiple_crate_versions`.
- Deny everywhere: `dbg_macro`, `unimplemented`, `todo`, `unreachable`, `undocumented_unsafe_blocks`.
- Deny in production, allow only in tests: `expect_used`, `panic`, `indexing_slicing`, `string_slice`, `unwrap_used`.

Check production separately with `-F clippy::unwrap_used`. Never weaken production checks or add source suppressions for test allowances.

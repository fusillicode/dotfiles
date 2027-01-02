use crate::support;

#[test]
#[ignore = "requires the pinned Dylint tools and FRS_RSL_DYLINT_LIB"]
fn test_error_message_case_when_repeating_rewrite_keeps_the_first_output() {
    support::rewrite_compiler_fixture("error-message-case", "error_message_case/rewrite").unwrap();
}

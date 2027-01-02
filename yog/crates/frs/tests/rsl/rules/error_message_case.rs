use crate::support;
use crate::support::Pipeline;

#[rstest::rstest]
fn test_error_message_case_when_repeating_rewrite_keeps_the_first_output(
    #[values(Pipeline::SingleRule, Pipeline::AllRules, Pipeline::AllRulesWithRepoConfig)] pipeline: Pipeline,
) {
    support::rewrite_source_fixture("error-message-case", "error_message_case/rewrite", pipeline).unwrap();
}

#[test]
fn test_error_message_case_when_reporting_preserves_source() {
    support::report_source_fixture("error-message-case", "error_message_case/rewrite").unwrap();
}

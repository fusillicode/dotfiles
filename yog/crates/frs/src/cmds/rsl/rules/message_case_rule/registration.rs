use crate::cmds::rsl::rules::DylintRule;

pub const ERROR_MESSAGE_CASE_RULE: DylintRule = DylintRule {
    id: "error-message-case",
    documentation: include_str!("../error_message_case_rule.md"),
    lint: "rsl_error_message_case",
};

pub const LOG_MESSAGE_CASE_RULE: DylintRule = DylintRule {
    id: "log-message-case",
    documentation: include_str!("../log_message_case_rule.md"),
    lint: "rsl_log_message_case",
};

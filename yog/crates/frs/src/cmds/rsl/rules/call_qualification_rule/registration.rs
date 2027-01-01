use crate::cmds::rsl::rules::DylintRule;
use crate::cmds::rsl::rules::Rule;

pub const CALL_QUALIFICATION_RULE: Rule = Rule::Dylint(DylintRule {
    id: "call-qualification",
    documentation: include_str!("../call_qualification_rule.md"),
    lint: "rsl_call_qualification",
});

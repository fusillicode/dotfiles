use crate::cmds::rsl::rules::DylintRule;

pub const EARLY_RETURN_RULE: DylintRule = DylintRule {
    id: "early-return",
    documentation: include_str!("../early_return_rule.md"),
    lint: "rsl_early_return",
};

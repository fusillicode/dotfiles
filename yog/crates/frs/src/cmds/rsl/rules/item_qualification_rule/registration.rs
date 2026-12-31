use crate::cmds::rsl::rules::DylintRule;
use crate::cmds::rsl::rules::Rule;

pub const ITEM_QUALIFICATION_RULE: Rule = Rule::Dylint(DylintRule {
    id: "item-qualification",
    documentation: include_str!("../item_qualification_rule.md"),
    lint: "rsl_item_qualification",
});

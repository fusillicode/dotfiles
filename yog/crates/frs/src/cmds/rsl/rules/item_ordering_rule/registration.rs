use crate::cmds::rsl::rules::DylintRule;

pub const ITEM_ORDERING_RULE: DylintRule = DylintRule {
    id: "item-ordering",
    documentation: include_str!("../item_ordering_rule.md"),
    lint: "rsl_item_ordering",
};

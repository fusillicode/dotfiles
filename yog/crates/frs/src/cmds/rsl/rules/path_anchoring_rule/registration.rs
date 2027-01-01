use crate::cmds::rsl::rules::DylintRule;

pub const PATH_ANCHORING_RULE: DylintRule = DylintRule {
    id: "path-anchoring",
    documentation: include_str!("../path_anchoring_rule.md"),
    lint: "rsl_path_anchoring",
};

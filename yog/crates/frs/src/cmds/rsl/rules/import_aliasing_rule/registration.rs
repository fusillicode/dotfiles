use crate::cmds::rsl::rules::DylintRule;
use crate::cmds::rsl::rules::Rule;

pub const IMPORT_ALIASING_RULE: Rule = Rule::Dylint(DylintRule {
    id: "import-aliasing",
    documentation: include_str!("../import_aliasing_rule.md"),
    lint: "rsl_import_aliasing",
});

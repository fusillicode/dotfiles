//! Register rule names and documentation and select rules for the source and compiler passes.
//!
//! Each rule owns its edit planning and explanations. Source rules return a plan from
//! `SourceRule::analyze`. Dylint rules register a compiler lint that emits findings and suggestions.
//! The engine applies edits and collects findings for both backends.
//! No rule-specific types or reason codes belong in the engine, analysis layer, or renderer.
//! Embed one Markdown file per rule. Its first line is the summary for `rsl list`.

use blank_lines_rule::BlankLinesRule;
use call_qualification_registration::CALL_QUALIFICATION_RULE;
use early_return_registration::EARLY_RETURN_RULE;
use import_aliasing_registration::IMPORT_ALIASING_RULE;
use item_ordering_registration::ITEM_ORDERING_RULE;
use item_qualification_registration::ITEM_QUALIFICATION_RULE;
use message_case_registration::ERROR_MESSAGE_CASE_RULE;
use message_case_registration::LOG_MESSAGE_CASE_RULE;
use path_anchoring_registration::PATH_ANCHORING_RULE;
use rootcause::Report;
use rootcause::report;
use visibility_rule::VisibilityRule;

use crate::cmds::rsl::analysis::RulePlan;
use crate::cmds::rsl::engine::FileContext;

mod blank_lines_rule;
#[path = "rules/call_qualification_rule/registration.rs"]
mod call_qualification_registration;
#[path = "rules/early_return_rule/registration.rs"]
mod early_return_registration;
#[path = "rules/import_aliasing_rule/registration.rs"]
mod import_aliasing_registration;
#[path = "rules/item_ordering_rule/registration.rs"]
mod item_ordering_registration;
#[path = "rules/item_qualification_rule/registration.rs"]
mod item_qualification_registration;
#[path = "rules/message_case_rule/registration.rs"]
mod message_case_registration;
#[path = "rules/path_anchoring_rule/registration.rs"]
mod path_anchoring_registration;
mod visibility_rule;

pub static BLANK_LINES_RULE: &dyn SourceRule = &BlankLinesRule;

#[derive(Clone, Copy)]
pub enum Rule {
    Source(&'static dyn SourceRule),
    Dylint(DylintRule),
}

impl Rule {
    pub fn id(&self) -> &'static str {
        match self {
            Self::Source(rule) => rule.id(),
            Self::Dylint(rule) => rule.id,
        }
    }

    pub fn documentation(&self) -> &'static str {
        match self {
            Self::Source(rule) => rule.documentation(),
            Self::Dylint(rule) => rule.documentation,
        }
    }
}

#[derive(Clone, Copy)]
pub struct DylintRule {
    pub id: &'static str,
    pub documentation: &'static str,
    pub lint: &'static str,
}

impl DylintRule {
    pub fn checks_all_owners(self) -> bool {
        self.id == EARLY_RETURN_RULE.id || self.requires_known_placements()
    }

    pub fn requires_known_placements(self) -> bool {
        self.id == PATH_ANCHORING_RULE.id
            || self.id == ITEM_ORDERING_RULE.id
            || self.id == ERROR_MESSAGE_CASE_RULE.id
            || self.id == LOG_MESSAGE_CASE_RULE.id
    }
}

// Compiler rules run in this order on each file. Qualifying calls can remove aliases.
static RULES: &[Rule] = &[
    Rule::Dylint(PATH_ANCHORING_RULE),
    CALL_QUALIFICATION_RULE,
    IMPORT_ALIASING_RULE,
    ITEM_QUALIFICATION_RULE,
    Rule::Source(&VisibilityRule),
    Rule::Dylint(ITEM_ORDERING_RULE),
    Rule::Dylint(ERROR_MESSAGE_CASE_RULE),
    Rule::Dylint(LOG_MESSAGE_CASE_RULE),
    Rule::Dylint(EARLY_RETURN_RULE),
    Rule::Source(BLANK_LINES_RULE),
];

pub trait SourceRule: Send + Sync {
    fn id(&self) -> &'static str;

    fn documentation(&self) -> &'static str;

    fn analyze<'source>(&self, ctx: &mut FileContext<'source>) -> rootcause::Result<RulePlan<'source>>;
}

pub enum SelectedRules {
    All,
    Only(Vec<Rule>),
    Modified,
}

impl SelectedRules {
    pub fn before_rustfmt(&self) -> impl Iterator<Item = &'static dyn SourceRule> + '_ {
        self.source().filter(|rule| rule.id() != BLANK_LINES_RULE.id())
    }

    pub fn source(&self) -> impl Iterator<Item = &'static dyn SourceRule> + '_ {
        self.iter().filter_map(|rule| match rule {
            Rule::Source(source) => Some(source),
            Rule::Dylint(_) => None,
        })
    }

    pub fn dylint(&self) -> impl Iterator<Item = DylintRule> + '_ {
        self.iter().filter_map(|rule| match rule {
            Rule::Source(_) => None,
            Rule::Dylint(dylint) => Some(dylint),
        })
    }

    pub fn has_dylint(&self) -> bool {
        self.dylint().next().is_some()
    }

    pub fn iter(&self) -> impl Iterator<Item = Rule> + '_ {
        let rules = match self {
            Self::All => RULES,
            Self::Only(rules) => rules,
            Self::Modified => &[Rule::Source(&VisibilityRule)],
        };

        rules.iter().copied()
    }
}

impl TryFrom<Vec<String>> for SelectedRules {
    type Error = Report;

    fn try_from(ids: Vec<String>) -> Result<Self, Self::Error> {
        if ids.is_empty() {
            return Ok(Self::All);
        }

        for id in &ids {
            lookup(id)?;
        }

        Ok(Self::Only(
            RULES
                .iter()
                .copied()
                .filter(|rule| ids.iter().any(|id| id == rule.id()))
                .collect(),
        ))
    }
}

pub fn lookup(id: &str) -> rootcause::Result<Rule> {
    RULES.iter().copied().find(|rule| rule.id() == id).ok_or_else(|| {
        let available: Vec<_> = RULES.iter().map(Rule::id).collect();

        report!("Unknown rsl rule")
            .attach(format!("rule={id}"))
            .attach(format!("available_rules={}", available.join(", ")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rules_when_registered_have_complete_documentation() {
        let mut ids = std::collections::HashSet::new();

        for rule in RULES {
            let id = rule.id();
            let docs = rule.documentation();
            let mut sections = docs.split("\n## ");
            let summary = sections.next().unwrap();

            assert!(ids.insert(id), "Duplicate rule {id}");
            assert_ne!(summary.trim(), "", "{id}");

            for heading in ["Why", "How it works", "Before", "After", "What stays unchanged"] {
                let (title, body) = sections.next().unwrap().split_once('\n').unwrap();

                assert_eq!(title, heading, "{id}");
                assert_ne!(body.trim(), "", "{id}: {heading}");
            }
        }
    }
}

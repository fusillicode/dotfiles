//! Render structured findings against the exact source snapshot inspected by the report pass.

use std::path::Path;
use std::path::PathBuf;

use crate::cmds::rsl::analysis::Finding;
use crate::cmds::rsl::analysis::FixStatus;

#[derive(Default)]
pub struct RslOutput {
    pub(super) reports: Vec<FileReport>,
}

impl RslOutput {
    pub fn has_violations(&self) -> bool {
        self.reports
            .iter()
            .any(|report| report.findings.iter().any(RuleFinding::is_violation))
    }

    pub fn render(&self) -> String {
        self.reports
            .iter()
            .flat_map(|report| report.findings.iter().map(|finding| finding.render(&report.path)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.reports.iter().all(|report| report.findings.is_empty())
    }
}

pub(super) struct FileReport {
    pub(super) path: PathBuf,
    pub(super) findings: Vec<RuleFinding>,
}

pub(super) struct RuleFinding {
    pub(super) rule_id: &'static str,
    pub(super) finding: Finding,
}

impl RuleFinding {
    pub const fn is_violation(&self) -> bool {
        matches!(self.finding.status, FixStatus::Violation)
    }

    fn render(&self, path: &Path) -> String {
        let location = format!(
            "{}:{}:{}",
            path.display(),
            self.finding.position.line,
            self.finding.position.column,
        );

        match &self.finding.status {
            FixStatus::Violation => format!("{location}: [{}] {}", self.rule_id, self.finding.description),
            FixStatus::Fixable => format!(
                "{location}: available [{}]: {}\n  Help: Run with --mode write to apply this change.",
                self.rule_id, self.finding.description,
            ),
            FixStatus::Blocked(reason) => format!(
                "{location}: skipped [{}/{}]: {}\n  Reason: {}\n  Help: {}",
                self.rule_id, reason.code, self.finding.description, reason.message, reason.help,
            ),
        }
    }
}

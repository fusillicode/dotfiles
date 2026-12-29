use portable_pty::ExitStatus;
use serde::Deserialize;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForegroundChange {
    Unchanged,
    LabelOnly,
    Activity,
}

impl ForegroundChange {
    pub(crate) const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unchanged, change) | (change, Self::Unchanged) => change,
            (Self::LabelOnly, Self::LabelOnly) => Self::LabelOnly,
            (Self::Activity, Self::Activity | Self::LabelOnly) | (Self::LabelOnly, Self::Activity) => Self::Activity,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PtyEvent {
    Exited,
    OutputReady,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PtyExitStatus {
    pub code: u32,
    pub signal: Option<String>,
    pub result: PtyExitResult,
}

impl From<&ExitStatus> for PtyExitStatus {
    fn from(status: &ExitStatus) -> Self {
        Self {
            code: status.exit_code(),
            signal: status.signal().map(ToOwned::to_owned),
            result: if status.success() {
                PtyExitResult::Succeeded
            } else {
                PtyExitResult::Failed
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PtyExitResult {
    Failed,
    Succeeded,
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;
    use crate::pty::event::ForegroundChange::Activity;
    use crate::pty::event::ForegroundChange::LabelOnly;
    use crate::pty::event::ForegroundChange::Unchanged;

    #[rstest::rstest]
    #[case(Unchanged, Unchanged, Unchanged)]
    #[case(Unchanged, LabelOnly, LabelOnly)]
    #[case(Unchanged, Activity, Activity)]
    #[case(LabelOnly, LabelOnly, LabelOnly)]
    #[case(LabelOnly, Activity, Activity)]
    #[case(Activity, Activity, Activity)]
    fn test_merge_when_changes_overlap_keeps_strongest_in_either_order(
        #[case] first: ForegroundChange,
        #[case] second: ForegroundChange,
        #[case] expected: ForegroundChange,
    ) {
        let changes = (first.merge(second), second.merge(first));

        assert_that!(changes, eq((expected, expected)));
    }
}

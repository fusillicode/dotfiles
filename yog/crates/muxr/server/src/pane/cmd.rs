use std::path::Path;

use libproc::proc_pid;
use libproc::processes;
use libproc::processes::ProcFilter;
use rootcause::Report;

use crate::pty::PtyHandle;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaneProcess {
    pub name: Option<String>,
    pub path: Option<String>,
    pub pid: u32,
}

impl PaneProcess {
    pub(super) fn cmd(&self) -> Option<PaneCmd<'_>> {
        let path = self.path.as_deref();
        let name = self.name.as_deref();

        let executable = path
            .and_then(process_executable)
            .or_else(|| name.and_then(process_executable))?;

        // Display validation needs the untrimmed source, even when matching used the fallback name.
        Some(PaneCmd {
            executable,
            path,
            raw_display: path.or(name)?,
        })
    }

    fn from_pid(pid: u32) -> Self {
        let raw = i32::try_from(pid).ok();

        Self {
            // Keep the PID even when a process exits between enumeration and lookup.
            name: raw.and_then(|id| proc_pid::name(id).ok()),
            path: raw.and_then(|id| proc_pid::pidpath(id).ok()),
            pid,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PaneCmd<'a> {
    pub(crate) executable: &'a str,
    pub(super) path: Option<&'a str>,
    raw_display: &'a str,
}

impl PaneCmd<'_> {
    pub(super) fn display_name(&self) -> Option<&str> {
        let name = self.raw_display.rsplit('/').next()?;

        if name.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }) {
            return None;
        }

        let name = name.trim();

        (!matches!(name, "" | "." | "..")).then_some(name)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PaneCmdSnapshot {
    pub fg_process_group: Option<u32>,
    pub fg_process_group_leader: Option<PaneProcess>,
    pub shell_pid: Option<u32>,
}

impl PaneCmdSnapshot {
    pub(crate) fn sample(fg_process_group: Option<u32>, shell_pid: Option<u32>) -> Self {
        Self {
            fg_process_group,
            fg_process_group_leader: fg_process_group.map(PaneProcess::from_pid),
            shell_pid,
        }
    }
}

impl TryFrom<&PtyHandle> for PaneCmdSnapshot {
    type Error = Report;

    fn try_from(handle: &PtyHandle) -> rootcause::Result<Self> {
        Ok(Self::sample(handle.fg_process_group(), handle.process_id()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaneCmdObservation {
    FgCmd(FgCmd),
    Shell,
    Unknown { reason: PaneCmdUnknownReason },
}

impl PaneCmdObservation {
    pub(crate) fn nvim_state(&self) -> NvimState {
        match self {
            Self::Shell => NvimState::NotRunning,
            Self::Unknown { .. } => NvimState::Unknown,
            Self::FgCmd(foreground)
                if foreground
                    .leader_cmd()
                    .is_some_and(|command| command.executable == "nvim") =>
            {
                NvimState::Running
            }
            Self::FgCmd(foreground) => match foreground.group_members() {
                Ok(members)
                    if members
                        .iter()
                        .filter_map(PaneProcess::cmd)
                        .any(|command| command.executable == "nvim") =>
                {
                    NvimState::Running
                }
                Ok(_) => NvimState::NotRunning,
                Err(_) => NvimState::Unknown,
            },
        }
    }
}

impl From<PaneCmdSnapshot> for PaneCmdObservation {
    fn from(snapshot: PaneCmdSnapshot) -> Self {
        let Some(fg_process_group) = snapshot.fg_process_group else {
            return Self::Unknown {
                reason: PaneCmdUnknownReason::MissingFgProcessGroup,
            };
        };

        if snapshot
            .shell_pid
            .is_some_and(|shell_pid| fg_process_group == shell_pid)
        {
            return Self::Shell;
        }

        let leader = snapshot.fg_process_group_leader;

        if let Some(process) = &leader
            && snapshot.shell_pid == Some(process.pid)
        {
            return Self::Shell;
        }

        Self::FgCmd(FgCmd::live(leader, fg_process_group, snapshot.shell_pid))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NvimState {
    Running,
    NotRunning,
    Unknown,
}

/// Fg command observation with a lazy same-process-group fallback.
///
/// Wrappers such as `agg` can stay the fg group leader while a configured agent is a child process. Consumers
/// check the leader first and only scan the process group when the leader itself is not tracked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FgCmd {
    leader: Option<PaneProcess>,
    process_group: FgProcessGroup,
    group_members: Option<Result<Vec<PaneProcess>, ProcessGroupLookupError>>,
}

impl FgCmd {
    pub fn group_members(&self) -> Result<Vec<PaneProcess>, ProcessGroupLookupError> {
        if let Some(group_members) = &self.group_members {
            return group_members.clone();
        }

        self.process_group.members()
    }

    #[cfg(test)]
    pub const fn from_test_cmd(leader: PaneProcess) -> Self {
        Self::from_test_group(leader.pid, Some(leader), Ok(Vec::new()))
    }

    #[cfg(test)]
    pub const fn from_test_group(
        group_id: u32,
        leader: Option<PaneProcess>,
        group_members: Result<Vec<PaneProcess>, ProcessGroupLookupError>,
    ) -> Self {
        Self {
            leader,
            process_group: FgProcessGroup {
                pid: group_id,
                shell_pid: None,
            },
            group_members: Some(group_members),
        }
    }

    pub(crate) fn leader_cmd(&self) -> Option<PaneCmd<'_>> {
        self.leader.as_ref().and_then(PaneProcess::cmd)
    }

    pub(crate) const fn group_id(&self) -> u32 {
        self.process_group.pid
    }

    const fn live(leader: Option<PaneProcess>, process_group: u32, shell_pid: Option<u32>) -> Self {
        Self {
            leader,
            process_group: FgProcessGroup {
                pid: process_group,
                shell_pid,
            },
            group_members: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessGroupLookupError {
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneCmdUnknownReason {
    MissingFgProcessGroup,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FgProcessGroup {
    pid: u32,
    shell_pid: Option<u32>,
}

impl FgProcessGroup {
    fn members(&self) -> Result<Vec<PaneProcess>, ProcessGroupLookupError> {
        let mut pids = processes::pids_by_type(ProcFilter::ByProgramGroup { pgrpid: self.pid })
            .map_err(|_| ProcessGroupLookupError::Failed)?;

        pids.sort_unstable();

        // Unreadable members still count when deciding if a pipeline has a single survivor.
        Ok(pids
            .into_iter()
            .filter(|pid| Some(*pid) != self.shell_pid)
            .map(PaneProcess::from_pid)
            .collect())
    }
}

fn process_executable(raw: &str) -> Option<&str> {
    let raw = raw.trim();

    if raw.is_empty() {
        return None;
    }

    Path::new(raw).file_name().and_then(|name| name.to_str()).or(Some(raw))
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_observe_pane_cmd_when_fg_leader_is_shell_returns_shell() {
        let observation = PaneCmdObservation::from(PaneCmdSnapshot {
            fg_process_group: Some(9322),
            fg_process_group_leader: Some(process(9322, "zsh")),
            shell_pid: Some(9322),
        });

        assert_that!(observation, eq(PaneCmdObservation::Shell));
    }

    #[test]
    fn test_observe_pane_cmd_when_fg_leader_has_path_returns_fg_cmd() {
        let observation = PaneCmdObservation::from(PaneCmdSnapshot {
            fg_process_group: Some(9400),
            fg_process_group_leader: Some(process_with_path(
                9400,
                "demo-aarch64-apple-darwin",
                "/opt/homebrew/Caskroom/demo/0.137.0/demo-aarch64-apple-darwin",
            )),
            shell_pid: Some(9322),
        });

        assert_that!(observation, matches_pattern!(PaneCmdObservation::FgCmd(anything())));

        let fg_cmd = match observation {
            PaneCmdObservation::FgCmd(fg_cmd) => fg_cmd,
            PaneCmdObservation::Shell | PaneCmdObservation::Unknown { .. } => {
                panic!("asserted foreground command")
            }
        };

        let cmd = fg_cmd.leader_cmd().expect("expected leader command");

        assert_that!(cmd.executable, eq("demo-aarch64-apple-darwin"));
        assert_that!(fg_cmd.leader.as_ref().map(|leader| leader.pid), eq(Some(9400)));
    }

    #[test]
    fn test_observe_pane_cmd_when_leader_is_missing_returns_fg_cmd_without_leader() {
        let observation = PaneCmdObservation::from(PaneCmdSnapshot {
            fg_process_group: Some(9400),
            fg_process_group_leader: None,
            shell_pid: Some(9322),
        });

        assert_that!(observation, matches_pattern!(PaneCmdObservation::FgCmd(anything())));

        let fg_cmd = match observation {
            PaneCmdObservation::FgCmd(fg_cmd) => fg_cmd,
            PaneCmdObservation::Shell | PaneCmdObservation::Unknown { .. } => {
                panic!("asserted foreground command")
            }
        };

        assert_that!(fg_cmd.leader_cmd(), none());
    }

    #[test]
    fn test_observe_pane_cmd_when_fg_group_has_child_command_returns_group_cmd() {
        let observation = PaneCmdObservation::FgCmd(FgCmd::from_test_group(
            17869,
            Some(process(17869, "agg")),
            Ok(vec![process(17989, "codex")]),
        ));

        assert_that!(observation, matches_pattern!(PaneCmdObservation::FgCmd(anything())));

        let fg_cmd = match observation {
            PaneCmdObservation::FgCmd(fg_cmd) => fg_cmd,
            PaneCmdObservation::Shell | PaneCmdObservation::Unknown { .. } => {
                panic!("asserted foreground command")
            }
        };

        assert_that!(
            fg_cmd.leader_cmd().expect("expected leader command").executable,
            eq("agg")
        );
        assert_that!(fg_cmd.group_members(), eq(Ok(vec![process(17989, "codex")])));
    }

    #[rstest::rstest]
    #[case::path(process_with_path(42, "other", "/bin/nvim "), Some("nvim"))]
    #[case::name(process(42, " nvim "), Some("nvim"))]
    #[case::control(process(42, "nvim\n"), None)]
    #[case::name_with_path(process(42, "/tools/nvim "), Some("nvim"))]
    #[case::blank_path(process_with_path(42, "nvim", "  "), None)]
    fn test_nvim_state_when_executable_has_whitespace_matches_independently_of_display(
        #[case] process: PaneProcess,
        #[case] expected_label: Option<&str>,
    ) {
        let cmd = process.cmd().expect("expected command");
        let label = cmd.display_name().map(str::to_owned);
        let observation = PaneCmdObservation::FgCmd(FgCmd::from_test_cmd(process));

        assert_that!(observation.nvim_state(), eq(NvimState::Running));
        assert_that!(label.as_deref(), eq(expected_label));
    }

    #[test]
    fn test_nvim_state_when_process_group_lookup_fails_returns_unknown() {
        let observation = PaneCmdObservation::FgCmd(FgCmd::from_test_group(
            17869,
            Some(process(17869, "shell-wrapper")),
            Err(ProcessGroupLookupError::Failed),
        ));

        assert_that!(observation.nvim_state(), eq(NvimState::Unknown));
    }

    #[test]
    fn test_observe_pane_cmd_when_cmd_exits_and_shell_is_fg_returns_shell() {
        let observation = PaneCmdObservation::from(PaneCmdSnapshot {
            fg_process_group: Some(9322),
            fg_process_group_leader: Some(process(9322, "zsh")),
            shell_pid: Some(9322),
        });

        assert_that!(observation, eq(PaneCmdObservation::Shell));
    }

    #[test]
    fn test_observe_pane_cmd_when_fg_is_untracked_returns_cmd() {
        let observation = PaneCmdObservation::from(PaneCmdSnapshot {
            fg_process_group: Some(4242),
            fg_process_group_leader: Some(process(4242, "nvim")),
            shell_pid: Some(9322),
        });

        assert_that!(observation, matches_pattern!(PaneCmdObservation::FgCmd(anything())));

        let fg_cmd = match observation {
            PaneCmdObservation::FgCmd(fg_cmd) => fg_cmd,
            PaneCmdObservation::Shell | PaneCmdObservation::Unknown { .. } => {
                panic!("asserted foreground command")
            }
        };

        assert_that!(
            fg_cmd.leader_cmd().expect("expected leader command").executable,
            eq("nvim")
        );
    }

    #[rstest::rstest]
    #[case(None, Some("safe"))]
    #[case(Some("/bin/東京\u{200d}x"), Some("東京\u{200d}x"))]
    #[case(Some(""), None)]
    #[case(Some("  "), None)]
    #[case(Some("/bin/."), None)]
    #[case(Some("/bin/.."), None)]
    #[case(Some("/bin/a\x1bb"), None)]
    #[case(Some("/bin/a\n"), None)]
    #[case(Some("/bin/a\u{202e}b"), None)]
    #[case(Some("/bin/a\u{2066}b"), None)]
    fn test_display_name_when_path_is_present_never_substitutes_process_name(
        #[case] path: Option<&str>,
        #[case] expected: Option<&str>,
    ) {
        let mut process = process(42, "safe");
        process.path = path.map(str::to_owned);
        let cmd = process.cmd().expect("process has a name");

        let name = cmd.display_name();

        assert_that!(name, eq(expected));
    }

    fn process(pid: u32, name: &str) -> PaneProcess {
        PaneProcess {
            name: Some(name.to_owned()),
            path: None,
            pid,
        }
    }

    fn process_with_path(pid: u32, name: &str, path: &str) -> PaneProcess {
        PaneProcess {
            name: Some(name.to_owned()),
            path: Some(path.to_owned()),
            pid,
        }
    }
}

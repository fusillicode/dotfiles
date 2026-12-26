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
    fn from_pid(pid: u32) -> Option<Self> {
        let Ok(pid_i32) = i32::try_from(pid) else {
            return None;
        };

        Some(Self {
            // Process lookup can race with foreground-process exit. Treat misses as absent metadata; observation stays
            // Unknown instead of clearing a live command from one failed sample.
            name: proc_pid::name(pid_i32).ok(),
            path: proc_pid::pidpath(pid_i32).ok(),
            pid,
        })
    }

    fn cmd(&self) -> Option<PaneCmd> {
        let executable =
            process_executable(self.path.as_deref()).or_else(|| process_executable(self.name.as_deref()))?;

        Some(PaneCmd {
            executable: executable.to_owned(),
            path: self.path.clone(),
            pid: self.pid,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaneCmd {
    pub executable: String,
    pub path: Option<String>,
    pub pid: u32,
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
            fg_process_group_leader: fg_process_group.and_then(PaneProcess::from_pid),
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
            Self::FgCmd(foreground) => match foreground.process_group_cmds() {
                Ok(commands) if commands.iter().any(|command| command.executable == "nvim") => NvimState::Running,
                Ok(_) => NvimState::NotRunning,
                Err(_) => NvimState::Unknown,
            },
        }
    }
}

impl From<&PaneCmdSnapshot> for PaneCmdObservation {
    fn from(snapshot: &PaneCmdSnapshot) -> Self {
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

        if let Some(process) = &snapshot.fg_process_group_leader {
            if snapshot.shell_pid.is_some_and(|shell_pid| process.pid == shell_pid) {
                return Self::Shell;
            }

            return Self::FgCmd(FgCmd::live(process.cmd(), fg_process_group, snapshot.shell_pid));
        }

        Self::FgCmd(FgCmd::live(None, fg_process_group, snapshot.shell_pid))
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
    leader_cmd: Option<PaneCmd>,
    process_group: FgProcessGroup,
    process_group_cmds: Option<Result<Vec<PaneCmd>, ProcessGroupLookupError>>,
}

impl FgCmd {
    pub const fn leader_cmd(&self) -> Option<&PaneCmd> {
        self.leader_cmd.as_ref()
    }

    pub fn process_group_cmds(&self) -> Result<Vec<PaneCmd>, ProcessGroupLookupError> {
        if let Some(process_group_cmds) = &self.process_group_cmds {
            return process_group_cmds.clone();
        }

        self.process_group.commands()
    }

    #[cfg(test)]
    pub const fn from_test_cmd(cmd: PaneCmd) -> Self {
        let pid = cmd.pid;
        let mut group = Self::from_test_group(Some(cmd), Ok(Vec::new()));
        group.process_group.pid = pid;

        group
    }

    #[cfg(test)]
    pub const fn from_test_group(
        leader_cmd: Option<PaneCmd>,
        process_group_cmds: Result<Vec<PaneCmd>, ProcessGroupLookupError>,
    ) -> Self {
        Self {
            leader_cmd,
            process_group: FgProcessGroup {
                pid: 0,
                shell_pid: None,
            },
            process_group_cmds: Some(process_group_cmds),
        }
    }

    pub(crate) const fn group_id(&self) -> u32 {
        self.process_group.pid
    }

    const fn live(leader_cmd: Option<PaneCmd>, process_group: u32, shell_pid: Option<u32>) -> Self {
        Self {
            leader_cmd,
            process_group: FgProcessGroup {
                pid: process_group,
                shell_pid,
            },
            process_group_cmds: None,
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
    fn commands(&self) -> Result<Vec<PaneCmd>, ProcessGroupLookupError> {
        process_group_members(self.pid).map(|members| {
            members
                .into_iter()
                .filter(|member| self.shell_pid != Some(member.pid))
                .filter_map(|member| member.cmd())
                .collect()
        })
    }
}

fn process_executable(raw: Option<&str>) -> Option<&str> {
    let raw = raw?.trim();

    if raw.is_empty() {
        return None;
    }

    Path::new(raw).file_name().and_then(|name| name.to_str()).or(Some(raw))
}

fn process_group_members(process_group: u32) -> Result<Vec<PaneProcess>, ProcessGroupLookupError> {
    let Ok(mut pids) = processes::pids_by_type(ProcFilter::ByProgramGroup { pgrpid: process_group }) else {
        return Err(ProcessGroupLookupError::Failed);
    };

    pids.sort_unstable();

    Ok(pids.into_iter().filter_map(PaneProcess::from_pid).collect())
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_observe_pane_cmd_when_fg_leader_is_shell_returns_shell() {
        let observation = PaneCmdObservation::from(&PaneCmdSnapshot {
            fg_process_group: Some(9322),
            fg_process_group_leader: Some(process(9322, "zsh")),
            shell_pid: Some(9322),
        });

        assert_that!(observation, eq(PaneCmdObservation::Shell));
    }

    #[test]
    fn test_observe_pane_cmd_when_fg_leader_has_path_returns_fg_cmd() {
        let observation = PaneCmdObservation::from(&PaneCmdSnapshot {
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
        assert_that!(cmd.pid, eq(9400));
    }

    #[test]
    fn test_observe_pane_cmd_when_leader_is_missing_returns_fg_cmd_without_leader() {
        let observation = PaneCmdObservation::from(&PaneCmdSnapshot {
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
            Some(cmd(17869, "agg")),
            Ok(vec![self::cmd(17989, "codex")]),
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
        assert_that!(fg_cmd.process_group_cmds(), eq(Ok(vec![self::cmd(17989, "codex")])));
    }

    #[test]
    fn test_nvim_state_when_process_group_lookup_fails_returns_unknown() {
        let observation = PaneCmdObservation::FgCmd(FgCmd::from_test_group(
            Some(cmd(17869, "shell-wrapper")),
            Err(ProcessGroupLookupError::Failed),
        ));

        assert_that!(observation.nvim_state(), eq(NvimState::Unknown));
    }

    #[test]
    fn test_observe_pane_cmd_when_cmd_exits_and_shell_is_fg_returns_shell() {
        let observation = PaneCmdObservation::from(&PaneCmdSnapshot {
            fg_process_group: Some(9322),
            fg_process_group_leader: Some(process(9322, "zsh")),
            shell_pid: Some(9322),
        });

        assert_that!(observation, eq(PaneCmdObservation::Shell));
    }

    #[test]
    fn test_observe_pane_cmd_when_fg_is_untracked_returns_cmd() {
        let observation = PaneCmdObservation::from(&PaneCmdSnapshot {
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

    fn cmd(pid: u32, executable: &str) -> PaneCmd {
        PaneCmd {
            executable: executable.to_owned(),
            path: None,
            pid,
        }
    }
}

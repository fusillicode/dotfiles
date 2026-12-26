//! Agent indicators for the current client attachment.
//!
//! muxr tracks one foreground agent per pane. Command matching supplies the label and selects
//! the signal source. A matched agent starts neutral. Only a recognized terminal signal can
//! mark it busy or request attention. Sibling panes in the same tab are independent.
//!
//! # Signal requirements
//!
//! - Codex, Claude Code and `OpenCode` need a CLI version that sends OSC 7501 program status. muxr answers capability
//!   queries because some clients, including Claude Code, check support before reporting. Desktop notifications have no
//!   effect on the indicator.
//! - Gemini CLI needs terminal title updates enabled. muxr reads the status prefix in OSC 0.
//! - Cursor CLI needs the optional status titles described below.
//!
//! # Cursor CLI
//!
//! Enable `display.showStatusIndicators` in Cursor CLI settings. It defaults to off.
//! muxr leaves this choice to the user because it also changes titles outside muxr.
//! With the setting off, a new Cursor pane keeps its neutral label even during work.
//!
//! muxr recognizes the icon and text at the end of an OSC 0 title, for example
//! `Fix login - ⏳ Working (main)`. The worktree suffix is optional. A plain chat name
//! or an unfamiliar title format leaves the last state unchanged.
//!
//! - Loading a conversation and reconnecting count as busy, as do planning and running commands.
//! - Waiting for you and Waiting for confirmation request attention in an unfocused pane.
//! - Reviewing changes and Ready both end work. Going from busy to either can request attention after startup,
//!   reconnection or cancellation. The title alone cannot distinguish these cases from successful completion. An
//!   initial Ready or Reviewing changes stays quiet.
//!
//! # Missing signals and identity changes
//!
//! Screen text, keystrokes and silence cannot reliably distinguish work from waiting.
//! There is no timeout. A missing final report can leave the pane busy. For example,
//! Codex CLI 0.180.0 can ask for input through `request_user_input_async` without sending
//! a blocked report. The pane can stay busy until the turn ends.
//!
//! A failed foreground lookup preserves the last state and discards unverified signals.
//! A confirmed shell, untracked command, new process group or different agent clears the
//! old state. A replacement with the same group and agent between samples can go unnoticed.
//!
//! Detaching discards status and unread requests. On reattach, a silent agent stays neutral
//! until it reports again. See [`lifecycle`] for focus, completion and child dialog rules.
use std::collections::HashMap;
use std::sync::Arc;

use bbtree::unsync::BBTreeMap;
use muxr_config::MuxrConfig;
use muxr_config::TrackedProcess;
use muxr_config::TrackedProcessId;
use muxr_core::PaneId;
use muxr_core::TrackedProcessState;
use parking_lot::Mutex;

use crate::pane::cmd::FgCmd;
use crate::pane::cmd::PaneCmdObservation;
use crate::pane::cmd::PaneCmdSnapshot;
use crate::pane::cmd::ProcessGroupLookupError;
use crate::pane::runtime::PaneRuntimes;
use crate::pane::tracked_process::lifecycle::Lifecycle;
use crate::pty::PtyHandle;
use crate::state::SessionLayout;
use crate::terminal::AgentSignal;

mod lifecycle;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaneTrackedProcessSnapshotEntry {
    label: String,
    state: TrackedProcessState,
}

impl PaneTrackedProcessSnapshotEntry {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub const fn state(&self) -> TrackedProcessState {
        self.state
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PaneTrackedProcessSnapshot {
    panes: BBTreeMap<PaneId, PaneTrackedProcessSnapshotEntry>,
}

impl PaneTrackedProcessSnapshot {
    pub fn panes(&self) -> impl Iterator<Item = (PaneId, &PaneTrackedProcessSnapshotEntry)> {
        self.panes.iter().map(|(pane_id, pane)| (*pane_id, pane))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TrackedProcessStateChange {
    Changed,
    #[default]
    Unchanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    group: u32,
    agent: TrackedProcessId,
    label: &'static str,
}

#[derive(Debug)]
struct TrackedPane {
    identity: Identity,
    lifecycle: Lifecycle,
}

#[derive(Debug, Default)]
struct PaneSlot {
    revision: u64,
    process: Option<TrackedPane>,
}

impl PaneSlot {
    fn observe(
        &mut self,
        identity: Option<Identity>,
        signals: Vec<AgentSignal>,
        focused: bool,
    ) -> TrackedProcessStateChange {
        let changed = self.process.as_ref().map(|p| p.identity) != identity;
        if changed {
            self.revision = self.revision.wrapping_add(1);
            self.process = identity.map(|identity| TrackedPane {
                identity,
                lifecycle: Lifecycle::default(),
            });
        }
        let Some(pane) = self.process.as_mut() else {
            return if changed {
                TrackedProcessStateChange::Changed
            } else {
                TrackedProcessStateChange::Unchanged
            };
        };
        let before = pane.lifecycle.state();
        for signal in signals {
            pane.lifecycle.apply(pane.identity.agent, signal, focused);
        }
        if changed || pane.lifecycle.state() != before {
            TrackedProcessStateChange::Changed
        } else {
            TrackedProcessStateChange::Unchanged
        }
    }
}

#[derive(Debug, Default)]
struct Attachment {
    by_pane: HashMap<PaneId, PaneSlot>,
    focused: Option<PaneId>,
}

// A client and its active PTY sinks share one attachment. Detaching drops the
// last sink, so a later client cannot inherit old status or acknowledgements.
#[derive(Clone, Debug, Default)]
pub struct PaneTrackedProcesses {
    inner: Arc<Mutex<Attachment>>,
}

impl PaneTrackedProcesses {
    pub(crate) fn observer(
        &self,
        config: Arc<MuxrConfig>,
        pane: PaneId,
        handle: &PtyHandle,
    ) -> crate::pty::AgentObserver {
        let processes = self.clone();
        let sample = handle.foreground_reader();
        let owner = self.clone();
        let foreground = handle.foreground_reader();
        crate::pty::AgentObserver {
            pending: None,
            stamp: Box::new(move || {
                let group = foreground().0?;
                let revision = owner.inner.lock().by_pane.get(&pane).map_or(0, |slot| slot.revision);
                Some((group, revision))
            }),
            apply: Box::new(move |signals| {
                let change = processes.refresh(
                    &config,
                    pane,
                    || {
                        let (group, shell) = sample();
                        PaneCmdObservation::from(&PaneCmdSnapshot::sample(group, shell))
                    },
                    signals,
                );
                change == TrackedProcessStateChange::Changed
            }),
        }
    }

    fn refresh(
        &self,
        config: &MuxrConfig,
        pane: PaneId,
        sample: impl FnOnce() -> PaneCmdObservation,
        signals: Vec<AgentSignal>,
    ) -> TrackedProcessStateChange {
        // Process enumeration can block. Do it outside the lock and discard a stale
        // observation if another reader has already discovered a replacement.
        let revision = self.inner.lock().by_pane.entry(pane).or_default().revision;
        let observation = sample();
        let identity = match tracked_process_observation_from_pane_cmd(config, &observation) {
            TrackedProcessCmdObservation::Tracked(process) => {
                let PaneCmdObservation::FgCmd(command) = &observation else {
                    return TrackedProcessStateChange::Unchanged;
                };
                Some(Identity {
                    group: command.group_id(),
                    agent: process.id,
                    label: process.label,
                })
            }
            TrackedProcessCmdObservation::TrustedUntracked => None,
            TrackedProcessCmdObservation::Unknown => return TrackedProcessStateChange::Unchanged,
        };

        let mut attached = self.inner.lock();
        let focused = attached.focused == Some(pane);
        let Some(slot) = attached.by_pane.get_mut(&pane) else {
            return TrackedProcessStateChange::Unchanged;
        };
        if slot.revision != revision {
            return TrackedProcessStateChange::Unchanged;
        }
        let change = slot.observe(identity, signals, focused);
        drop(attached);
        change
    }

    pub fn observe_runtime_pane_cmds(
        &self,
        config: &MuxrConfig,
        runtimes: &PaneRuntimes,
        pane_ids: &[PaneId],
    ) -> rootcause::Result<TrackedProcessStateChange> {
        let mut changes = TrackedProcessStateChange::Unchanged;
        for pane in pane_ids {
            let handle = runtimes.handle(*pane)?;
            let change = self.refresh(
                config,
                *pane,
                || PaneCmdObservation::from(&PaneCmdSnapshot::sample(handle.fg_process_group(), handle.process_id())),
                Vec::new(),
            );
            if change == TrackedProcessStateChange::Changed {
                changes = change;
            }
        }
        Ok(changes)
    }

    #[cfg(test)]
    pub(crate) fn observe_test_status(
        &self,
        config: &MuxrConfig,
        pane: PaneId,
        observation: &PaneCmdObservation,
        bytes: &[u8],
    ) -> rootcause::Result<()> {
        let mut term =
            crate::terminal::TerminalState::with_scrollback(&muxr_core::TerminalSize::new(80, 24)?, config.scrollback);
        let _result = term.process(bytes);
        self.refresh(config, pane, || observation.clone(), term.take_agent_signals());
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn observe_pane_cmd(
        &self,
        config: &MuxrConfig,
        pane: PaneId,
        observation: &PaneCmdObservation,
    ) -> TrackedProcessStateChange {
        self.refresh(config, pane, || observation.clone(), Vec::new())
    }

    pub fn acknowledge_active_pane_attention(
        &self,
        config: &MuxrConfig,
        layout: &SessionLayout,
        runtimes: &PaneRuntimes,
    ) -> rootcause::Result<()> {
        let active = layout.active_pane_id()?;
        self.acknowledge_attention(active);
        self.observe_runtime_pane_cmds(config, runtimes, &[active])?;
        Ok(())
    }

    pub fn acknowledge_attention(&self, pane: PaneId) {
        let mut attached = self.inner.lock();
        attached.focused = Some(pane);
        if let Some(process) = attached.by_pane.get_mut(&pane).and_then(|slot| slot.process.as_mut()) {
            process.lifecycle.acknowledge();
        }
    }

    pub fn attention_pane_ids(&self, layout: &SessionLayout) -> Vec<PaneId> {
        let attached = self.inner.lock();
        let mut panes = Vec::new();
        layout.for_each_pane_id(|id| {
            if let Some(process) = attached.by_pane.get(&id).and_then(|slot| slot.process.as_ref())
                && process.lifecycle.state() == TrackedProcessState::Unseen
            {
                panes.push(id);
            }
        });
        panes
    }

    pub fn snapshot(&self, layout: &SessionLayout) -> PaneTrackedProcessSnapshot {
        let attached = self.inner.lock();
        let mut panes = BBTreeMap::new();
        layout.for_each_pane_id(|id| {
            if let Some(process) = attached.by_pane.get(&id).and_then(|slot| slot.process.as_ref()) {
                panes.insert(
                    id,
                    PaneTrackedProcessSnapshotEntry {
                        label: process.identity.label.to_owned(),
                        state: process.lifecycle.state(),
                    },
                );
            }
        });
        PaneTrackedProcessSnapshot { panes }
    }

    pub fn remove_pane(&self, pane: PaneId) -> TrackedProcessStateChange {
        if self.inner.lock().by_pane.remove(&pane).is_some() {
            TrackedProcessStateChange::Changed
        } else {
            TrackedProcessStateChange::Unchanged
        }
    }
}
#[derive(Clone, Copy, Debug)]
enum TrackedProcessCmdObservation<'a> {
    Tracked(&'a TrackedProcess),
    TrustedUntracked,
    Unknown,
}

fn tracked_process_observation_from_pane_cmd<'a>(
    config: &'a MuxrConfig,
    observation: &PaneCmdObservation,
) -> TrackedProcessCmdObservation<'a> {
    match observation {
        PaneCmdObservation::FgCmd(fg_cmd) => tracked_process_from_fg_cmd(config, fg_cmd),
        PaneCmdObservation::Shell => TrackedProcessCmdObservation::TrustedUntracked,
        PaneCmdObservation::Unknown { .. } => TrackedProcessCmdObservation::Unknown,
    }
}

fn tracked_process_from_fg_cmd<'a>(config: &'a MuxrConfig, fg_cmd: &FgCmd) -> TrackedProcessCmdObservation<'a> {
    let leader_cmd = fg_cmd.leader_cmd();

    if let Some(cmd) = leader_cmd
        && let Some(tracked_process) = config.tracked_process_for_cmd(&cmd.executable, cmd.path.as_deref())
    {
        return TrackedProcessCmdObservation::Tracked(tracked_process);
    }

    match fg_cmd.process_group_cmds() {
        Ok(process_group_cmds) => {
            let tracked_process = process_group_cmds
                .iter()
                .find_map(|cmd| config.tracked_process_for_cmd(&cmd.executable, cmd.path.as_deref()));

            match (tracked_process, leader_cmd) {
                (Some(tracked_process), _) => TrackedProcessCmdObservation::Tracked(tracked_process),
                (None, Some(_)) => TrackedProcessCmdObservation::TrustedUntracked,
                (None, None) => TrackedProcessCmdObservation::Unknown,
            }
        }
        Err(ProcessGroupLookupError::Failed) => TrackedProcessCmdObservation::Unknown,
    }
}

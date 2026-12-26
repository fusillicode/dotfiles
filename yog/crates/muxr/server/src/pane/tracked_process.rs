//! One foreground agent per pane. Sibling panes are independent.
//! Command matching sets the label and signal source. Status starts neutral.
//! See [`lifecycle`] for focus, completion and child dialogs.
//!
//! # CLI requirements
//!
//! | Agent | Signal | Required |
//! |---|---|---|
//! | Codex, Claude Code, `OpenCode` | OSC 7501 | CLI version that reports program status |
//! | Gemini | OSC 0 prefix | Dynamic terminal titles |
//! | Cursor | OSC 0 suffix | `display.showStatusIndicators: true` |
//!
//! muxr answers OSC 7501 capability queries. Claude Code checks support before reporting.
//!
//! # Cursor
//!
//! **Status titles default to off.** Cursor stays neutral until you enable them manually.
//! The setting also affects terminals outside muxr.
//!
//! `Fix login - ⏳ Working (main)` matches by icon and text. The worktree is optional.
//! Plain chat names and unknown titles preserve the last state.
//!
//! | Title status | Effect |
//! |---|---|
//! | Working, Planning, Queued, Running shell command | Busy |
//! | Loading conversation, Reconnecting, Moving to cloud | Busy |
//! | Waiting for you, Waiting for confirmation | Request attention if unfocused |
//! | Ready, Reviewing changes | Complete only after Busy |
//!
//! Startup, reconnects and cancellations can look like successful completion.
//!
//! # Limits and resets
//!
//! - **OSC only.** Screen text, keystrokes, notifications and silence cannot reliably signal work.
//! - **No timeout.** Missing reports can leave a pane busy. Codex 0.180.0 can skip `blocked` for
//!   `request_user_input_async`, leaving Busy until the turn ends.
//! - **Failed foreground lookups** preserve state and discard unverified reports.
//! - **Foreground changes** clear state on a shell, untracked command, new process group or different agent. A
//!   same-agent replacement in the same group can go undetected between samples.
//! - **Rapid handoffs** can misattribute buffered reports because PTY output lacks writer identity. We accept this rare
//!   race in interactive use. Only the indicator is wrong until a new signal or reset.
//! - **Detaching** drops status and unread requests. Reattached panes stay neutral until a fresh report.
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

// A client and its active PTY sinks share one attachment. Detaching drops the
// last sink, so a later client cannot inherit old status or acknowledgements.
#[derive(Clone, Debug, Default)]
pub struct PaneTrackedProcesses {
    inner: Arc<Mutex<Attachment>>,
}

impl PaneTrackedProcesses {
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

                let revision = owner
                    .inner
                    .lock()
                    .by_pane
                    .entry(pane)
                    .or_default()
                    .revision_for_group(group);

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

        let identity = match TrackedProcessCmdObservation::from_pane_cmd(config, &observation) {
            TrackedProcessCmdObservation::Tracked(identity) => Some(identity),
            TrackedProcessCmdObservation::TrustedUntracked => None,
            TrackedProcessCmdObservation::Unknown => return TrackedProcessStateChange::Unchanged,
        };

        let mut attached = self.inner.lock();
        let focused = attached.focused == Some(pane);

        let Some(slot) = attached.by_pane.get_mut(&pane) else {
            return TrackedProcessStateChange::Unchanged;
        };

        if !slot.accepts_sample(revision, identity) {
            return TrackedProcessStateChange::Unchanged;
        }

        let change = slot.observe(identity, signals, focused);
        drop(attached);

        change
    }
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
    // A partial frame can arrive before the first command sample for its group.
    // Stamp it with the revision that discovering this group will publish.
    fn revision_for_group(&self, group: u32) -> u64 {
        if self.process.as_ref().is_some_and(|p| p.identity.group == group) {
            self.revision
        } else {
            self.revision.wrapping_add(1)
        }
    }

    fn accepts_sample(&self, revision: u64, identity: Option<Identity>) -> bool {
        if self.revision == revision {
            return true;
        }

        // A timer can publish the same identity while we sample it. Leaving
        // and returning also matches the identity, but advances twice.
        self.revision == revision.wrapping_add(1) && self.process.as_ref().is_some_and(|p| Some(p.identity) == identity)
    }

    fn observe(
        &mut self,
        identity: Option<Identity>,
        signals: Vec<AgentSignal>,
        focused: bool,
    ) -> TrackedProcessStateChange {
        let mut changed = self.process.as_ref().map(|p| p.identity) != identity;

        if changed {
            self.revision = self.revision.wrapping_add(1);

            self.process = identity.map(|identity| TrackedPane {
                identity,
                lifecycle: Lifecycle::default(),
            });
        }

        if let Some(pane) = self.process.as_mut() {
            let before = pane.lifecycle.state();

            for signal in signals {
                pane.lifecycle.apply(pane.identity.agent, signal, focused);
            }

            changed |= pane.lifecycle.state() != before;
        }

        if changed {
            return TrackedProcessStateChange::Changed;
        }

        TrackedProcessStateChange::Unchanged
    }
}

#[derive(Debug, Default)]
struct Attachment {
    by_pane: HashMap<PaneId, PaneSlot>,
    focused: Option<PaneId>,
}

#[derive(Clone, Copy, Debug)]
enum TrackedProcessCmdObservation {
    Tracked(Identity),
    TrustedUntracked,
    Unknown,
}

impl TrackedProcessCmdObservation {
    fn from_pane_cmd(config: &MuxrConfig, observation: &PaneCmdObservation) -> Self {
        match observation {
            PaneCmdObservation::FgCmd(command) => Self::from_fg_cmd(config, command),
            PaneCmdObservation::Shell => Self::TrustedUntracked,
            PaneCmdObservation::Unknown { .. } => Self::Unknown,
        }
    }

    fn from_fg_cmd(config: &MuxrConfig, command: &FgCmd) -> Self {
        let tracked = |process: &TrackedProcess| {
            Self::Tracked(Identity {
                group: command.group_id(),
                agent: process.id,
                label: process.label,
            })
        };

        let leader = command.leader_cmd();

        if let Some(cmd) = leader
            && let Some(process) = config.tracked_process_for_cmd(&cmd.executable, cmd.path.as_deref())
        {
            return tracked(process);
        }

        let members = match command.process_group_cmds() {
            Ok(members) => members,
            Err(ProcessGroupLookupError::Failed) => return Self::Unknown,
        };

        if let Some(process) = members
            .iter()
            .find_map(|cmd| config.tracked_process_for_cmd(&cmd.executable, cmd.path.as_deref()))
        {
            return tracked(process);
        }

        if leader.is_none() {
            return Self::Unknown;
        }

        Self::TrustedUntracked
    }
}

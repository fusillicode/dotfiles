//! Foreground labels and agent activity per attached pane. Ordinary programs never own activity.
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
//! # Codex
//!
//! muxr displays the terminal title Codex sends. To show chat names in the sidebar, set
//! `terminal_title = ["thread-name"]` under `[tui]` in `~/.codex/config.toml`. With
//! `["project-name"]`, chats in the same project share a title. This setting does not affect activity reports.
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
//!   race in interactive use. This can affect both the title and the indicator.
//! - **Detaching** drops titles, status and unread requests. Reattached panes stay neutral until a fresh report.
use std::collections::HashMap;
use std::sync::Arc;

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
use crate::pty::ForegroundChange;
use crate::pty::PtyHandle;
use crate::state::PaneSnapshotFields;
use crate::state::SessionLayout;
use crate::terminal::AgentSignal;

mod lifecycle;

#[cfg(test)]
mod tests;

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
    ) -> rootcause::Result<ForegroundChange> {
        let mut changes = ForegroundChange::Unchanged;

        for pane in pane_ids {
            let handle = runtimes.handle(*pane)?;

            let change = self.refresh(
                config,
                *pane,
                || PaneCmdObservation::from(PaneCmdSnapshot::sample(handle.fg_process_group(), handle.process_id())),
                Vec::new(),
            );

            changes = changes.merge(change);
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

    pub fn snapshot(&self, layout: &SessionLayout) -> PaneSnapshotFields {
        let attached = self.inner.lock();
        let mut fields = PaneSnapshotFields::default();

        layout.for_each_pane_id(|id| {
            if let Some((label, state, title)) = attached.by_pane.get(&id).and_then(PaneSlot::snapshot) {
                fields.insert(id, label.to_owned(), state, title.to_owned());
            }
        });

        fields
    }

    pub fn remove_pane(&self, pane: PaneId) -> ForegroundChange {
        if self.inner.lock().by_pane.remove(&pane).is_some() {
            ForegroundChange::Activity
        } else {
            ForegroundChange::Unchanged
        }
    }

    pub fn observer(&self, config: Arc<MuxrConfig>, pane: PaneId, handle: &PtyHandle) -> crate::pty::AgentObserver {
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
                processes.refresh(
                    &config,
                    pane,
                    || {
                        let (group, shell) = sample();

                        PaneCmdObservation::from(PaneCmdSnapshot::sample(group, shell))
                    },
                    signals,
                )
            }),
        }
    }

    #[cfg(test)]
    pub fn observe_test_status(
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
    pub fn observe_pane_cmd(
        &self,
        config: &MuxrConfig,
        pane: PaneId,
        observation: &PaneCmdObservation,
    ) -> ForegroundChange {
        self.refresh(config, pane, || observation.clone(), Vec::new())
    }

    fn refresh(
        &self,
        config: &MuxrConfig,
        pane: PaneId,
        read_cmd: impl FnOnce() -> PaneCmdObservation,
        signals: Vec<AgentSignal>,
    ) -> ForegroundChange {
        // Process enumeration can block. Do it outside the lock and discard a stale
        // observation if another reader has already discovered a replacement.
        let sample = self.inner.lock().begin_sample(pane);
        let observation = TrackedProcessCmdObservation::from_pane_cmd(config, &read_cmd());

        self.inner.lock().finish_sample(sample, observation, signals)
    }
}

#[derive(Debug, Default)]
struct Attachment {
    next_sample: u64,
    by_pane: HashMap<PaneId, PaneSlot>,
    focused: Option<PaneId>,
}

impl Attachment {
    fn begin_sample(&mut self, pane: PaneId) -> Sample {
        self.next_sample = self.next_sample.wrapping_add(1);
        let sample_id = self.next_sample;

        let slot = self.by_pane.entry(pane).or_insert_with(|| PaneSlot {
            latest_verified: sample_id,
            latest_label: sample_id,
            ..PaneSlot::default()
        });

        Sample {
            pane,
            revision: slot.revision,
            id: sample_id,
        }
    }

    fn finish_sample(
        &mut self,
        sample: Sample,
        observation: TrackedProcessCmdObservation,
        signals: Vec<AgentSignal>,
    ) -> ForegroundChange {
        let Some(slot) = self.by_pane.get_mut(&sample.pane) else {
            return ForegroundChange::Unchanged;
        };

        // A failed lookup can clear an ordinary label, but cannot disprove an agent
        // report still being sampled. Only verified observations supersede that report.
        let (identity, label) = match observation {
            TrackedProcessCmdObservation::Tracked(agent) => (Some(agent), None),
            TrackedProcessCmdObservation::TrustedUntracked(label) => (None, label),
            TrackedProcessCmdObservation::Unknown(label) => {
                if slot.process.is_some() || slot.revision != sample.revision {
                    return ForegroundChange::Unchanged;
                }

                return slot.update_label(sample.id, label);
            }
        };

        if !slot.accepts_verified_sample(sample, identity) {
            return ForegroundChange::Unchanged;
        }

        slot.latest_verified = slot.latest_verified.max(sample.id);
        let change = slot.observe(identity, signals, self.focused == Some(sample.pane));

        if identity.is_some() {
            slot.label = None;

            return change;
        }

        change.merge(slot.update_label(sample.id, label))
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    pane: PaneId,
    revision: u64,
    id: u64,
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
    title: String,
}

impl TrackedPane {
    fn apply(&mut self, signals: Vec<AgentSignal>, focused: bool) -> ForegroundChange {
        let before = self.lifecycle.state();
        let mut change = ForegroundChange::Unchanged;

        for signal in signals {
            let title = match &signal {
                AgentSignal::Title(text) | AgentSignal::WindowTitle(text) => Some(text.as_str()),
                AgentSignal::Reset => Some(""),
                AgentSignal::ActivityOnlyTitle(_) | AgentSignal::Prompt | AgentSignal::Status(_) => None,
            };

            if let Some(text) = title
                && self.title != text
            {
                text.clone_into(&mut self.title);
                change = ForegroundChange::LabelOnly;
            }

            self.lifecycle.apply(self.identity.agent, signal, focused);
        }

        if self.lifecycle.state() == before {
            change
        } else {
            ForegroundChange::Activity
        }
    }
}

#[derive(Debug, Default)]
struct PaneSlot {
    latest_verified: u64,
    latest_label: u64,
    label: Option<String>,
    revision: u64,
    process: Option<TrackedPane>,
}

impl PaneSlot {
    fn update_label(&mut self, sample_id: u64, label: Option<String>) -> ForegroundChange {
        if self.latest_label > sample_id {
            return ForegroundChange::Unchanged;
        }

        self.latest_label = sample_id;

        if self.label == label {
            return ForegroundChange::Unchanged;
        }

        self.label = label;

        ForegroundChange::LabelOnly
    }

    fn snapshot(&self) -> Option<(&str, TrackedProcessState, &str)> {
        if let Some(agent) = &self.process {
            return Some((agent.identity.label, agent.lifecycle.state(), &agent.title));
        }

        Some((self.label.as_deref()?, TrackedProcessState::None, ""))
    }

    // A partial frame can arrive before the first command sample for its group.
    // Stamp it with the revision that discovering this group will publish.
    fn revision_for_group(&self, group: u32) -> u64 {
        if self.process.as_ref().is_some_and(|p| p.identity.group == group) {
            self.revision
        } else {
            self.revision.wrapping_add(1)
        }
    }

    fn accepts_verified_sample(&self, sample: Sample, identity: Option<Identity>) -> bool {
        // An older discovery can advance the revision while a newer lookup is in flight.
        if sample.id >= self.latest_verified {
            return true;
        }

        // A late report can still belong to the same agent if a timer discovered it
        // first. Leaving and returning to that identity advances the revision twice.
        self.process.as_ref().is_some_and(|p| Some(p.identity) == identity)
            && (self.revision == sample.revision || self.revision == sample.revision.wrapping_add(1))
    }

    fn observe(&mut self, identity: Option<Identity>, signals: Vec<AgentSignal>, focused: bool) -> ForegroundChange {
        // We track the agent by process group. If a wrapper restarts the same agent in that group
        // between samples, the old title can remain until the new instance sends a title or a reset.
        let changed = self.process.as_ref().map(|p| p.identity) != identity;

        if changed {
            self.revision = self.revision.wrapping_add(1);

            self.process = identity.map(|identity| TrackedPane {
                identity,
                lifecycle: Lifecycle::default(),
                title: String::new(),
            });
        }

        let update = self
            .process
            .as_mut()
            .map_or(ForegroundChange::Unchanged, |pane| pane.apply(signals, focused));

        if changed { ForegroundChange::Activity } else { update }
    }
}

#[derive(Debug)]
enum TrackedProcessCmdObservation {
    Tracked(Identity),
    TrustedUntracked(Option<String>),
    Unknown(Option<String>),
}

impl TrackedProcessCmdObservation {
    fn from_pane_cmd(config: &MuxrConfig, observation: &PaneCmdObservation) -> Self {
        match observation {
            PaneCmdObservation::FgCmd(command) => Self::from_fg_cmd(config, command),
            PaneCmdObservation::Shell => Self::TrustedUntracked(None),
            PaneCmdObservation::Unknown { .. } => Self::Unknown(None),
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
            && let Some(process) = config.tracked_process_for_cmd(cmd.executable, cmd.path)
        {
            return tracked(process);
        }

        let members = match command.group_members() {
            Ok(members) => members,
            Err(ProcessGroupLookupError::Failed) => return Self::Unknown(None),
        };

        let mut survivor = None;

        for member in &members {
            let Some(cmd) = member.cmd() else {
                continue;
            };

            if let Some(process) = config.tracked_process_for_cmd(cmd.executable, cmd.path) {
                return tracked(process);
            }

            if leader.is_none() && members.len() == 1 {
                survivor = cmd.display_name().map(str::to_owned);
            }
        }

        leader.map_or(Self::Unknown(survivor), |cmd| {
            Self::TrustedUntracked(cmd.display_name().map(str::to_owned))
        })
    }
}

impl PaneCmdObservation {
    // Launch decisions must not inherit the tracker's last known identity on a failed lookup.
    pub fn tracked_process_id(&self, config: &MuxrConfig) -> Option<TrackedProcessId> {
        match TrackedProcessCmdObservation::from_pane_cmd(config, self) {
            TrackedProcessCmdObservation::Tracked(identity) => Some(identity.agent),
            TrackedProcessCmdObservation::TrustedUntracked(_) | TrackedProcessCmdObservation::Unknown(_) => None,
        }
    }
}

use muxr_config::TrackedProcessId;
use muxr_core::PaneId;
use muxr_core::TabId;
use rootcause::report;

use crate::client::session::ClientSessionState;
use crate::pane::cmd::PaneCmdObservation;
use crate::pane::cmd::PaneCmdSnapshot;
use crate::pane::fullscreen;
use crate::pty::PtyHandle;
use crate::pty::ShellCmd;
use crate::state::Pane;
use crate::state::PaneAttentionState;
use crate::state::PaneState;
use crate::state::PaneTree;
use crate::state::SessionLayout;
use crate::state::SessionMetadata;
use crate::state::Tab;
use crate::state::persisted;
use crate::tab::focus::TabFocusClientOutcome;

impl SessionLayout {
    pub fn create_tab(&mut self, metadata: &SessionMetadata) -> rootcause::Result<PaneId> {
        let insert_index = self
            .active_tab_index()?
            .checked_add(1)
            .ok_or_else(|| report!("Tab insert index overflowed"))?;

        let tab_id = TabId::new(self.next_tab_number()?)?;
        let mut ids = self.next_pane_number()?..=u32::MAX;
        let source = self.active_tab()?;
        let pane_tree = source.pane_tree.mirror_shells(source.active_pane, metadata, &mut ids)?;
        let active_pane = pane_tree.last_focused_pane().id;

        self.entries.insert(
            insert_index,
            Tab {
                active_pane,
                id: tab_id,
                pane_tree,
                title: format!("tab {}", tab_id.get()),
            },
        );

        self.active_tab = tab_id;

        Ok(active_pane)
    }
}

impl PaneTree {
    fn mirror_shells(
        &self,
        active: PaneId,
        metadata: &SessionMetadata,
        ids: &mut impl Iterator<Item = u32>,
    ) -> rootcause::Result<Self> {
        match self {
            Self::Split {
                axis,
                first_ratio,
                first,
                second,
            } => Ok(Self::Split {
                axis: *axis,
                first_ratio: *first_ratio,
                first: Box::new(first.mirror_shells(active, metadata, ids)?),
                second: Box::new(second.mirror_shells(active, metadata, ids)?),
            }),
            Self::Pane(source) => {
                let id = PaneId::new(ids.next().ok_or_else(|| report!("Pane number overflowed"))?)?;
                let focused = source.id == active;

                Ok(Self::Pane(Pane {
                    attention_state: PaneAttentionState::Idle,
                    cmd_label: metadata.cmd_label.clone(),
                    cwd: if focused {
                        metadata.cwd.clone()
                    } else {
                        source.cwd.clone()
                    },
                    // Collapsed splits show the most recently focused leaf.
                    focus_seq: u64::from(focused),
                    id,
                    started_at: metadata.started_at,
                    state: PaneState::Running,
                    title: metadata.cmd_label.clone(),
                }))
            }
        }
    }
}

pub fn handle_create_tab_cmd_client(state: &mut ClientSessionState<'_>) -> rootcause::Result<TabFocusClientOutcome> {
    let previous_pane = state.layout.active_pane_id()?;
    let handle = state.runtimes.handle(previous_pane)?;
    let observation = PaneCmdObservation::from(PaneCmdSnapshot::try_from(&handle)?);
    let command = mirror_startup_command(observation.tracked_process_id(&state.config.user_config))?;

    // Keep directory refreshes private until every shell and sink is ready.
    let mut candidate = state.layout.clone();
    let _synced = state.runtimes.sync_layout_cwds(&mut candidate);
    let metadata = crate::server::active_pane_session_metadata(state.config, &candidate)?;
    let active = candidate.create_tab(&metadata)?;
    let shell = state.stage_tab_panes(candidate.active_tab()?)?;

    *state.layout = candidate;
    // Shell exits can leave a fullscreen entry for the tab and pane IDs we just reused.
    fullscreen::clear_active_tab_for_layout_mutation(state);
    // ACK: We expect a missing tab on restart to be rare. Saving must fail and the server
    // must exit before a retry succeeds. The next layout sync already retries the save.
    // Rolling back live panes on a transient write error would add cleanup complexity
    // and discard a usable mirror to avoid that small risk.
    persisted::save_cwd_changes(&state.config.paths, state.layout, true);

    if let Some(command) = command {
        queue_startup_command(active, &shell, &command);
    }

    Ok(TabFocusClientOutcome::Render { previous_pane })
}

fn queue_startup_command(pane_id: PaneId, shell: &PtyHandle, command: &ShellCmd) {
    // The tab is already live. A failed enqueue must not disconnect the client or replay input.
    if let Err(error) = shell.write_input(command.shell_input_line().as_bytes()) {
        tracing::warn!(%pane_id, %error, "Could not queue mirrored pane startup command");
    }
}

fn mirror_startup_command(agent: Option<TrackedProcessId>) -> rootcause::Result<Option<ShellCmd>> {
    match agent {
        Some(TrackedProcessId::Codex) => ShellCmd::with_args("codex", ["fork"]).map(Some),
        Some(TrackedProcessId::Claude) => ShellCmd::with_args("claude", ["--resume", "--fork-session"]).map(Some),
        // Cursor requires the user to run /fork after selecting a chat.
        Some(TrackedProcessId::Cursor) => ShellCmd::with_args("agent", ["--resume"]).map(Some),
        Some(TrackedProcessId::Gemini | TrackedProcessId::Opencode) | None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_create_tab_when_nested_mirrors_shells_and_focus() -> rootcause::Result<()> {
        use crate::pane::split::PaneSplitAxis;
        use crate::pane::split::PaneSplitRatio;
        use crate::state::test_helpers::metadata;

        let config = muxr_config::MuxrConfig::new()?;
        let session = muxr_core::SessionName::default_name()?;
        let mut layout = SessionLayout::initial(&session, metadata("old", 1))?;

        let middle = layout.split_active_pane(
            config.layout,
            SessionMetadata {
                cwd: "/var".to_owned(),
                ..metadata("agent", 2)
            },
            PaneSplitAxis::Vertical,
        )?;

        layout.split_active_pane(
            config.layout,
            SessionMetadata {
                cwd: "/".to_owned(),
                ..metadata("editor", 3)
            },
            PaneSplitAxis::Horizontal,
        )?;

        layout.active_tab_mut()?.focus_pane(middle)?;

        if let PaneTree::Split { first_ratio, .. } = &mut layout.active_tab_mut()?.pane_tree {
            *first_ratio = PaneSplitRatio::new(650)?;
        }

        let source = layout.active_tab()?.clone();

        let shell = SessionMetadata {
            cwd: "/var".to_owned(),
            ..metadata("sh", 4)
        };

        let active = layout.create_tab(&shell)?;

        let tab = layout.active_tab()?;

        test_that::assert_that!(active, eq(PaneId::new(5)?));
        test_that::assert_that!(layout.entries.first(), eq(Some(&source)));
        test_that::assert_that!(tab.active_pane, eq(active));
        test_that::assert_that!(tab.pane_tree.last_focused_pane().id, eq(active));
        test_that::assert_that!(tab.pane_ids(), eq(vec![PaneId::new(4)?, active, PaneId::new(6)?]));

        for (old, new) in source.panes().into_iter().zip(tab.panes()) {
            test_that::assert_that!(&new.cwd, eq(&old.cwd));
            test_that::assert_that!(new.cmd_label.as_str(), eq("sh"));
            test_that::assert_that!(new.title.as_str(), eq("sh"));
            test_that::assert_that!(new.started_at, eq(4));
        }

        let size = muxr_core::TerminalSize::new(120, 40)?;

        let areas = |tab: &Tab| -> rootcause::Result<Vec<_>> {
            Ok(tab
                .pane_layout(&size)?
                .regions()
                .iter()
                .map(|region| region.area)
                .collect())
        };

        test_that::assert_that!(areas(tab)?, eq(areas(&source)?));

        Ok(())
    }

    #[rstest::rstest]
    #[case::codex(Some(TrackedProcessId::Codex), Some("codex fork\n"))]
    #[case::claude(Some(TrackedProcessId::Claude), Some("claude --resume --fork-session\n"))]
    #[case::cursor(Some(TrackedProcessId::Cursor), Some("agent --resume\n"))]
    #[case::gemini(Some(TrackedProcessId::Gemini), None)]
    #[case::opencode(Some(TrackedProcessId::Opencode), None)]
    #[case::untracked(None, None)]
    fn test_mirror_startup_command_when_classified_selects_native_picker(
        #[case] agent: Option<TrackedProcessId>,
        #[case] expected: Option<&str>,
    ) -> rootcause::Result<()> {
        let command = mirror_startup_command(agent)?;

        test_that::assert_that!(command.map(|cmd| cmd.shell_input_line()).as_deref(), eq(expected));

        Ok(())
    }

    #[test]
    fn test_queue_startup_command_when_writer_stopped_warns_once() -> rootcause::Result<()> {
        let session = muxr_core::SessionName::default_name()?;
        let pane_id = PaneId::new(4)?;

        let pty = crate::pty::PtySession::spawn(
            &ShellCmd::new("/bin/cat")?,
            "/tmp",
            &muxr_core::TerminalSize::new(80, 24)?,
            muxr_config::ScrollbackConfig::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
        )?;

        let shell = pty.handle();
        drop(pty);
        let command = ShellCmd::with_args("codex", ["fork"])?;

        let log = crate::session::tracing::collect_test_log(&session, || {
            queue_startup_command(pane_id, &shell, &command);

            Ok(())
        })?;

        test_that::assert_that!(
            log.matches("Could not queue mirrored pane startup command").count(),
            eq(1)
        );
        test_that::assert_that!(log, contains_substring("pane-4"));

        Ok(())
    }
}

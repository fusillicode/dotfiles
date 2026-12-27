use std::io::Write;
use std::sync::Arc;

use muxr_config::ScrollbackDumpStyle;
use muxr_core::PaneId;
use muxr_core::TerminalSize;
use rootcause::prelude::ResultExt;
use rootcause::report;
use tokio::sync::Notify;

use crate::pane::cwd;
use crate::pane::layout::PaneRegion;
use crate::pty::PtyExitStatus;
use crate::pty::PtyHandle;
use crate::pty::PtySession;
use crate::pty::ShellCmd;
use crate::server::ServerConfig;
use crate::session::start_seed::SessionStartSeed;
use crate::state::PaneSnapshotFields;
use crate::state::SessionLayout;

pub struct PaneRuntimes {
    pane_exit_notify: Arc<Notify>,
    panes: Vec<PaneRuntime>,
}

impl PaneRuntimes {
    pub fn spawn_for_start_seed(
        config: &ServerConfig,
        start_seed: &SessionStartSeed,
        size: &TerminalSize,
        pane_exit_notify: Arc<Notify>,
    ) -> rootcause::Result<Self> {
        let mut panes = Vec::new();

        for pane in start_seed.layout.panes() {
            let startup_cmd = start_seed
                .startup_cmds
                .iter()
                .find(|(startup_pane_id, _cmd)| *startup_pane_id == pane.id);

            let runtime = PaneRuntime {
                fixed_label: None,
                session: PtySession::spawn(
                    &config.shell_cmd,
                    &pane.cwd,
                    size,
                    config.user_config.scrollback,
                    Arc::clone(&pane_exit_notify),
                )?,
                id: pane.id,
            };

            if let Some((_pane_id, cmd)) = startup_cmd {
                // External-layout commands are startup input, not the pane lifetime process. A one-shot command such
                // as `demo process start` may exit immediately, but the shell pane must remain part of the layout.
                let _scrolled = runtime
                    .session
                    .handle()
                    .write_input(cmd.shell_input_line().as_bytes())?;
            }

            panes.push(runtime);
        }

        Ok(Self {
            pane_exit_notify,
            panes,
        })
    }

    pub fn spawn_pane(
        &mut self,
        pane_id: PaneId,
        cwd: &str,
        config: &ServerConfig,
        size: &TerminalSize,
    ) -> rootcause::Result<()> {
        self.panes.push(PaneRuntime {
            id: pane_id,
            fixed_label: None,
            session: PtySession::spawn(
                &config.shell_cmd,
                cwd,
                size,
                config.user_config.scrollback,
                Arc::clone(&self.pane_exit_notify),
            )?,
        });

        Ok(())
    }

    pub fn spawn_cmd_pane(
        &mut self,
        pane_id: PaneId,
        cwd: &str,
        cmd: &ShellCmd,
        fixed_label: Option<String>,
        config: &ServerConfig,
        size: &TerminalSize,
    ) -> rootcause::Result<()> {
        self.panes.push(PaneRuntime {
            id: pane_id,
            fixed_label,
            session: PtySession::spawn(
                cmd,
                cwd,
                size,
                config.user_config.scrollback,
                Arc::clone(&self.pane_exit_notify),
            )?,
        });

        Ok(())
    }

    pub fn handle(&self, pane_id: PaneId) -> rootcause::Result<PtyHandle> {
        self.panes
            .iter()
            .find(|pane| pane.id == pane_id)
            .map(|pane| pane.session.handle())
            .ok_or_else(|| report!("Pane runtime is missing").attach(format!("pane_id={pane_id}")))
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        self.panes.iter().map(|pane| pane.id).collect()
    }

    pub fn apply_fixed_labels(&self, fields: &mut PaneSnapshotFields) {
        for pane in &self.panes {
            if let Some(label) = &pane.fixed_label {
                fields.set_fixed_label(pane.id, label.clone());
            }
        }
    }

    pub fn remove(&mut self, pane_id: PaneId) {
        self.panes.retain(|pane| pane.id != pane_id);
    }

    pub const fn set_status(&self) -> PaneRuntimeSetStatus {
        if self.panes.is_empty() {
            PaneRuntimeSetStatus::Empty
        } else {
            PaneRuntimeSetStatus::HasPanes
        }
    }

    pub fn exited_panes(&self) -> rootcause::Result<Vec<(PaneId, PtyExitStatus)>> {
        let mut exited_panes = Vec::new();

        for pane in &self.panes {
            let handle = pane.session.handle();

            if handle.exit_state() == crate::pty::PtyExitState::Exited {
                let Some(exit_status) = handle.exit_status() else {
                    return Err(report!("Exited pane is missing exit status").attach(format!("pane_id={}", pane.id)));
                };

                exited_panes.push((pane.id, exit_status));
            }
        }

        Ok(exited_panes)
    }

    pub fn resize_panes(&self, regions: &[PaneRegion]) -> rootcause::Result<()> {
        for region in regions {
            self.handle(region.id)?
                .resize(&TerminalSize::new(region.area.size.cols, region.area.size.rows)?)?;
        }

        Ok(())
    }

    pub fn write_scrollback_dump(
        &self,
        pane_id: PaneId,
        style: ScrollbackDumpStyle,
        writer: &mut impl Write,
    ) -> rootcause::Result<()> {
        self.handle(pane_id)?.write_scrollback_dump(style, writer)
    }

    pub fn sync_layout_cwds(&self, layout: &mut SessionLayout) -> bool {
        self.sync_pane_cwds(layout, |_| true)
    }

    pub fn sync_pane_cwds(&self, layout: &mut SessionLayout, include: impl Fn(PaneId) -> bool) -> bool {
        let mut changed = false;

        for runtime in self.panes.iter().filter(|runtime| include(runtime.id)) {
            let Some(pane) = layout.pane_mut(runtime.id) else {
                continue;
            };

            // A foreground program may have changed its own cwd independently of the shell.
            let handle = runtime.session.handle();

            if let Some(pid) = handle.process_id()
                && let Some(cwd) = cwd::changed_shell_cwd(pid, &pane.cwd)
                && handle.exit_state() == crate::pty::PtyExitState::Running
            {
                pane.cwd = cwd;
                changed = true;
            }
        }

        changed
    }

    pub fn take_screen_dirty_panes(&self) -> Vec<PaneId> {
        let mut screen_dirty_panes = Vec::new();

        for pane in &self.panes {
            if pane.session.handle().take_screen_dirty() == crate::pty::PtyScreenDmg::Dirty {
                screen_dirty_panes.push(pane.id);
            }
        }

        screen_dirty_panes
    }

    /// Clear attached-client output wakeup gates before consuming their sticky output state.
    pub fn acknowledge_output_wakeups(&self) {
        for pane in &self.panes {
            pane.session.handle().acknowledge_output_wakeup();
        }
    }

    /// Re-publish sticky output after a non-output event consumed bounded-channel capacity.
    pub fn retry_output_wakeups(&self) -> rootcause::Result<()> {
        for pane in &self.panes {
            pane.session.handle().retry_output_wakeup()?;
        }

        Ok(())
    }

    pub fn take_foreground_changes(&self) -> (Vec<PaneId>, bool) {
        let mut activity = Vec::new();
        let mut labels_changed = false;

        for pane in &self.panes {
            let handle = pane.session.handle();
            labels_changed |= handle.take_label_dirty();

            if handle.take_status_dirty() {
                activity.push(pane.id);
            }
        }

        (activity, labels_changed)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaneRuntimeSetStatus {
    Empty,
    HasPanes,
}

pub fn spawn_pane_or_restore_layout(
    layout: &mut SessionLayout,
    previous_layout: SessionLayout,
    pane_id: PaneId,
    config: &ServerConfig,
    runtimes: &mut PaneRuntimes,
    terminal_size: &TerminalSize,
) -> rootcause::Result<PaneId> {
    // New panes update layout and runtimes together; rollback the layout if PTY spawn fails so render cannot see
    // pane metadata without a runtime.
    let cwd = layout
        .pane(pane_id)
        .map(|pane| pane.cwd.clone())
        .ok_or_else(|| report!("New pane is missing from server layout").attach(format!("pane_id={pane_id}")))?;

    let spawn_result = runtimes.spawn_pane(pane_id, &cwd, config, terminal_size);

    if let Err(error) = spawn_result {
        *layout = previous_layout;

        return Err(error).attach("rolled back muxr layout after pane spawn failure");
    }

    Ok(pane_id)
}

struct PaneRuntime {
    id: PaneId,
    session: PtySession,
    fixed_label: Option<String>,
}

#[cfg(test)]
pub mod test_helpers {
    use crate::pane::runtime::*;

    pub fn empty_runtimes() -> PaneRuntimes {
        PaneRuntimes {
            pane_exit_notify: Arc::new(tokio::sync::Notify::new()),
            panes: Vec::new(),
        }
    }
}

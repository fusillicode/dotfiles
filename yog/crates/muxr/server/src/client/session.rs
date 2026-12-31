use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use bbtree::unsync::BBTreeSet;
use kanal::Receiver;
use kanal::Sender;
use muxr_core::AttachAccepted;
use muxr_core::AttachRequest;
use muxr_core::LayoutSnapshot;
use muxr_core::PaneId;
use muxr_core::ServerEvent;
use muxr_core::TerminalSize;
use muxr_transport::ServerConnection;
use muxr_transport::ServerRequestReader;
use rootcause::report;
use tokio::task::JoinHandle;

use crate::client::heartbeat::HeartbeatStatus;
use crate::client::heartbeat::HeartbeatTracker;
use crate::client::timers::ClientTimers;
use crate::keyboard_input::ServerInputMode;
use crate::pane::cmd::NvimState;
use crate::pane::cmd::PaneCmdObservation;
use crate::pane::cmd::PaneCmdSnapshot;
use crate::pane::fullscreen::PaneFullscreen;
use crate::pane::runtime::PaneRuntimes;
use crate::pane::tracked_process::PaneTrackedProcesses;
use crate::pty::PtyEvent;
use crate::pty::PtyHandle;
use crate::pty::PtySinkGuard;
use crate::render_state::ClientLifecycleAction;
use crate::render_state::ClientRenderDmg;
use crate::render_state::ClientSessionFlow;
use crate::render_state::ClientSessionSelectBias;
use crate::render_worker::RenderWorker;
use crate::scrollback_editor::ScrollbackEditorState;
use crate::server::ServerConfig;
use crate::session::delete::DeleteSessions;
use crate::session::runtime::PANE_OUTPUT_EVENT_CHANNEL_LIMIT;
use crate::session::runtime::ReapResult;
use crate::session::runtime::SessionClientMessage;
use crate::session::runtime::SessionPaneOutputMessage;
use crate::session::runtime::SessionRuntimeTimerMessage;
use crate::state::PaneTreeRightPane;
use crate::state::SessionLayout;
use crate::state::Tab;

#[cfg(test)]
mod tests;

pub struct ClientSessionState<'a> {
    pub pane_tracked_processes: PaneTrackedProcesses,
    pub config: &'a ServerConfig,
    pub delete_sessions: &'a DeleteSessions,
    pub input_mode: ServerInputMode,
    pub last_layout_snapshot: LayoutSnapshot,
    pub layout: &'a mut SessionLayout,
    pub pane_fullscreen: PaneFullscreen,
    pty_event_sender: &'a Sender<PtyEvent>,
    pub render_worker: &'a mut RenderWorker,
    pub runtimes: &'a mut PaneRuntimes,
    pub scrollback_editor: Option<ScrollbackEditorState>,
    sink_guards: &'a mut Vec<ClientPtySink>,
    pub terminal_size: TerminalSize,
}

impl ClientSessionState<'_> {
    pub fn stage_tab_panes(&mut self, tab: &Tab) -> rootcause::Result<PtyHandle> {
        let panes = tab.panes();

        let result = panes
            .iter()
            .try_for_each(|pane| {
                self.runtimes
                    .spawn_pane(pane.id, &pane.cwd, self.config, &self.terminal_size)?;

                attach_pane_sink_to_state(self, pane.id)
            })
            .and_then(|()| self.runtimes.handle(tab.active_pane));

        if result.is_err() {
            // All IDs are fresh. No client timers can see them before we publish the layout.
            for pane in panes {
                remove_pane_client_resources(self, pane.id);
                self.runtimes.remove(pane.id);
            }
        }

        result
    }

    pub fn open_file_pane_route(&self, source_pane_id: PaneId) -> rootcause::Result<OpenFilePaneRoute> {
        let right_pane = self.layout.active_tab()?.pane_tree.right_pane_of(source_pane_id);

        let nvim_state = match right_pane {
            PaneTreeRightPane::Pane(right_pane_id) => self.pane_nvim_state(right_pane_id),
            PaneTreeRightPane::Missing => NvimState::Unknown,
        };

        Ok(open_file_pane_route_for_right_pane(right_pane, nvim_state))
    }

    pub fn focus_pane_for_open_file(&mut self, pane_id: PaneId) -> rootcause::Result<()> {
        let previous_pane = self.layout.active_pane_id()?;
        self.layout.active_tab_mut()?.focus_pane(pane_id)?;

        if previous_pane != pane_id {
            crate::pane::focus::write_active_pane_focus_events(previous_pane, self)?;
            crate::state::persisted::write_metadata(&self.config.paths, self.layout)?;
        }

        self.pane_tracked_processes.acknowledge_active_pane_attention(
            self.config.user_config.as_ref(),
            self.layout,
            self.runtimes,
        )?;

        Ok(())
    }

    fn pane_nvim_state(&self, pane_id: PaneId) -> NvimState {
        let Ok(handle) = self.runtimes.handle(pane_id) else {
            return NvimState::Unknown;
        };

        let Ok(snapshot) = PaneCmdSnapshot::try_from(&handle) else {
            return NvimState::Unknown;
        };

        PaneCmdObservation::from(snapshot).nvim_state()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenFilePaneRoute {
    ExistingNvim(PaneId),
    NewRightSplit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReapedPanes {
    Unchanged,
    LayoutChanged,
    Stop,
}

pub fn attach_pane_sink_to_state(state: &mut ClientSessionState<'_>, pane_id: PaneId) -> rootcause::Result<()> {
    let output_wakeup_pending = state.sink_guards.first().map_or_else(
        || Arc::new(AtomicBool::new(false)),
        |sink| Arc::clone(&sink.output_wakeup_pending),
    );

    state.sink_guards.push(attach_pane_sink(
        state.runtimes,
        state.pty_event_sender,
        pane_id,
        &output_wakeup_pending,
        state.config,
        &state.pane_tracked_processes,
    )?);

    Ok(())
}

pub fn remove_pane_from_client_state(
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    pane_id: PaneId,
) -> rootcause::Result<()> {
    state.sink_guards.retain(|sink| sink.pane_id != pane_id);

    remove_live_pane_tracking(state, timers, pane_id)
}

pub async fn handle_client(
    config: &ServerConfig,
    connection: ServerConnection,
    attach_request: AttachRequest,
    delete_sessions: &DeleteSessions,
    layout: &mut SessionLayout,
    runtimes: &mut PaneRuntimes,
) -> rootcause::Result<ClientSessionCompletion> {
    crate::screen_render::resize_panes_to_layout(layout, runtimes, &attach_request.terminal_size)?;
    let (pty_event_sender, pty_event_receiver) = kanal::bounded(PANE_OUTPUT_EVENT_CHANNEL_LIMIT);
    let pane_tracked_processes = PaneTrackedProcesses::default();
    pane_tracked_processes.acknowledge_attention(layout.active_pane_id()?);
    let mut sink_guards = attach_pane_sinks(runtimes, &pty_event_sender, config, &pane_tracked_processes)?;
    let (mut request_reader, event_writer) = connection.split();
    pane_tracked_processes.observe_runtime_pane_cmds(&config.user_config, runtimes, &layout.pane_ids())?;

    let mut render_worker = RenderWorker::default();
    let mut event_writer = render_worker.attach_writer(event_writer, config.client_write_timeout)?;

    let (layout_snapshot, pane_regions, initial_render) = crate::screen_render::initial_client_render_input(
        config,
        layout,
        runtimes,
        &pane_tracked_processes,
        &attach_request.terminal_size,
        &mut render_worker,
    )?;

    let last_layout_snapshot = layout_snapshot.clone();

    if crate::event_writer::send_event_with_timeout(
        &mut event_writer,
        &ServerEvent::Attached(AttachAccepted {
            layout: layout_snapshot,
            pane_regions,
        }),
        config.client_write_timeout,
    )
    .await?
    .session_flow()
        == ClientSessionFlow::Disconnect
    {
        render_worker.shutdown().await?;

        return Ok(ClientSessionCompletion {
            render_worker,
            result: Ok(()),
        });
    }

    let initial_render = render_worker.stage_render(initial_render)?;

    if crate::event_writer::send_render_with_timeout(&mut event_writer, &initial_render, config.client_write_timeout)
        .await?
        .session_flow()
        == ClientSessionFlow::Disconnect
    {
        render_worker.shutdown().await?;

        return Ok(ClientSessionCompletion {
            render_worker,
            result: Ok(()),
        });
    }

    let (mut async_pty_receiver, bridge_handle) = spawn_pty_event_bridge(pty_event_receiver);

    let mut client_state = ClientSessionState {
        pane_tracked_processes,
        config,
        delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot,
        layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size: attach_request.terminal_size,
    };

    let result = run_client_session(
        &mut request_reader,
        &mut event_writer,
        &mut client_state,
        &mut async_pty_receiver,
    )
    .await;

    let restore_result = crate::scrollback_editor::restore_without_render(&mut client_state);

    if let Ok(outcome) = &restore_result
        && let Some(editor_pane_id) = outcome.editor_pane_id
    {
        remove_pane_client_resources(&mut client_state, editor_pane_id);
    }

    drop(client_state);

    drop(sink_guards);
    drop(pty_event_sender);
    drop(async_pty_receiver);

    bridge_handle
        .await
        .map_err(|error| report!("Server PTY bridge task panicked").attach(format!("{error}")))?;

    let result = match result {
        Ok(()) => restore_result.map(|_| ()),
        Err(error) => {
            let _ = restore_result.inspect_err(|restore_error| {
                crate::session::tracing::scrollback::restore_failed(restore_error);
            });

            Err(error)
        }
    };

    Ok(ClientSessionCompletion { render_worker, result })
}

pub struct ClientSessionCompletion {
    render_worker: RenderWorker,
    result: rootcause::Result<()>,
}

impl ClientSessionCompletion {
    pub async fn finish(mut self) -> rootcause::Result<()> {
        self.render_worker.shutdown().await?;

        self.result
    }
}

pub async fn handle_reaped_panes(
    state: &mut ClientSessionState<'_>,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    timers: &mut ClientTimers,
) -> rootcause::Result<ReapedPanes> {
    let previous_pane_before_restore = state.layout.active_pane_id()?;
    let restored_editor = crate::scrollback_editor::restore_before_reap_if_needed(state)?;

    if let Some(editor_pane_id) = restored_editor.editor_pane_id {
        remove_pane_from_client_state(state, timers, editor_pane_id)?;
    }

    let previous_pane_before_reap = state.layout.active_pane_id()?;

    match crate::session::runtime::reap_exited_panes(state.config, state.layout, state.runtimes)? {
        ReapResult::Final => Ok(ReapedPanes::Stop),
        ReapResult::NoExitedPanes => {
            if restored_editor.status() == crate::scrollback_editor::ScrollbackEditorRestoreStatus::Unchanged {
                return Ok(ReapedPanes::Unchanged);
            }

            crate::pane::focus::write_active_pane_focus_events(previous_pane_before_restore, state)?;

            match crate::screen_render::send_layout_and_baseline(event_writer, state).await? {
                ClientSessionFlow::Continue => Ok(ReapedPanes::LayoutChanged),
                ClientSessionFlow::Disconnect => Ok(ReapedPanes::Stop),
            }
        }
        ReapResult::Removed { pane_ids } => {
            // Keep the common single-pane reap allocation-free. Batched reaps build membership once so cleanup does
            // not become sink_guards * removed_panes work.
            match pane_ids.as_slice() {
                [] => {}
                [pane_id] => state.sink_guards.retain(|sink| sink.pane_id != *pane_id),
                pane_ids => {
                    let pane_ids: BBTreeSet<_> = pane_ids.iter().copied().collect();
                    state.sink_guards.retain(|sink| !pane_ids.contains(&sink.pane_id));
                }
            }

            // Drop the sinks before removing records. A final PTY read must finish
            // before a pane ID can be reused by a subsequent split.
            for pane_id in &pane_ids {
                remove_live_pane_tracking(state, timers, *pane_id)?;
            }

            let previous_pane =
                if restored_editor.status() == crate::scrollback_editor::ScrollbackEditorRestoreStatus::Restored {
                    previous_pane_before_restore
                } else {
                    previous_pane_before_reap
                };

            crate::pane::focus::write_active_pane_focus_events(previous_pane, state)?;

            match crate::screen_render::resize_panes_and_render(event_writer, state).await? {
                ClientSessionFlow::Continue => Ok(ReapedPanes::LayoutChanged),
                ClientSessionFlow::Disconnect => Ok(ReapedPanes::Stop),
            }
        }
    }
}

struct ClientPtySink {
    guard: PtySinkGuard,
    pane_id: PaneId,
    output_wakeup_pending: Arc<AtomicBool>,
}

fn open_file_pane_route_for_right_pane(right_pane: PaneTreeRightPane, nvim_state: NvimState) -> OpenFilePaneRoute {
    match right_pane {
        PaneTreeRightPane::Pane(right_pane_id) if nvim_state == NvimState::Running => {
            OpenFilePaneRoute::ExistingNvim(right_pane_id)
        }
        PaneTreeRightPane::Pane(_) | PaneTreeRightPane::Missing => OpenFilePaneRoute::NewRightSplit,
    }
}

fn attach_pane_sinks(
    runtimes: &PaneRuntimes,
    sender: &Sender<PtyEvent>,
    config: &ServerConfig,
    processes: &PaneTrackedProcesses,
) -> rootcause::Result<Vec<ClientPtySink>> {
    let gate = Arc::new(AtomicBool::new(false));

    runtimes
        .pane_ids()
        .into_iter()
        .map(|pane| attach_pane_sink(runtimes, sender, pane, &gate, config, processes))
        .collect()
}

fn attach_pane_sink(
    runtimes: &PaneRuntimes,
    sender: &Sender<PtyEvent>,
    pane_id: PaneId,
    output_wakeup_pending: &Arc<AtomicBool>,
    config: &ServerConfig,
    processes: &PaneTrackedProcesses,
) -> rootcause::Result<ClientPtySink> {
    let handle = runtimes.handle(pane_id)?;
    let observer = processes.observer(Arc::clone(&config.user_config), pane_id, &handle);

    Ok(ClientPtySink {
        guard: handle.attach_observer(sender.clone(), Arc::clone(output_wakeup_pending), observer),
        pane_id,
        output_wakeup_pending: Arc::clone(output_wakeup_pending),
    })
}

fn remove_pane_client_resources(state: &mut ClientSessionState<'_>, pane_id: PaneId) {
    // Only for panes without live client timers.
    state.sink_guards.retain(|sink| sink.pane_id != pane_id);
    // Pane IDs are allocated from the live layout max, so a removed high ID can be reused on the next split.
    state.pane_tracked_processes.remove_pane(pane_id);
}

fn remove_live_pane_tracking(
    state: &ClientSessionState<'_>,
    timers: &mut ClientTimers,
    pane_id: PaneId,
) -> rootcause::Result<()> {
    // Prompt-submit sampling fires after a short delay, so live pane removal must clear the timer entry before the
    // runtime disappears; otherwise a later sample can ask for a stale pane handle and tear down the client session.
    state.pane_tracked_processes.remove_pane(pane_id);
    timers.remove_cmd_handoff_sample_pane(pane_id)?;

    timers.remove_output_activity_sample_pane(pane_id)
}

fn spawn_pty_event_bridge(
    pty_event_receiver: Receiver<PtyEvent>,
) -> (tokio::sync::mpsc::Receiver<SessionPaneOutputMessage>, JoinHandle<()>) {
    let (async_pty_sender, async_pty_receiver) = tokio::sync::mpsc::channel(PANE_OUTPUT_EVENT_CHANNEL_LIMIT);

    // kanal 0.1.1 documents async receives as unsuitable for `tokio::select!` cancellation. Keep this bridge so the
    // client loop can select PTY output against requests and timers without risking a lost output wakeup.
    let bridge_handle =
        tokio::task::spawn_blocking(move || forward_pty_events_to_async(&pty_event_receiver, &async_pty_sender));

    (async_pty_receiver, bridge_handle)
}

fn forward_pty_events_to_async(
    pty_event_receiver: &Receiver<PtyEvent>,
    async_pty_sender: &tokio::sync::mpsc::Sender<SessionPaneOutputMessage>,
) {
    while let Ok(event) = pty_event_receiver.recv() {
        if async_pty_sender
            .blocking_send(SessionPaneOutputMessage::from(event))
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
fn pty_event_channel() -> (Sender<PtyEvent>, Receiver<PtyEvent>) {
    kanal::bounded(PANE_OUTPUT_EVENT_CHANNEL_LIMIT)
}

async fn run_client_session(
    request_reader: &mut ServerRequestReader,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    pty_event_receiver: &mut tokio::sync::mpsc::Receiver<SessionPaneOutputMessage>,
) -> rootcause::Result<()> {
    run_client_session_loop(
        request_reader,
        event_writer,
        state,
        pty_event_receiver,
        ClientSessionSelectBias::Output,
    )
    .await
}

#[expect(
    clippy::too_many_lines,
    reason = "the two biased select branches keep request/output priority ordering explicit"
)]
async fn run_client_session_loop(
    request_reader: &mut ServerRequestReader,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    pty_event_receiver: &mut tokio::sync::mpsc::Receiver<SessionPaneOutputMessage>,
    mut select_bias: ClientSessionSelectBias,
) -> rootcause::Result<()> {
    let mut timers = ClientTimers::new(state.config)?;
    let mut heartbeat = HeartbeatTracker::default();
    let mut render_dmg = ClientRenderDmg::Clean;

    loop {
        if heartbeat.sync_delivery() == ClientSessionFlow::Disconnect {
            return Ok(());
        }

        if crate::client::lifecycle::client_should_exit(
            state.sink_guards.iter().map(|sink| sink.guard.output_freshness()),
            state.config.client_heartbeat_timeout,
            state.delete_sessions,
            heartbeat.response_started_at(),
        ) == ClientLifecycleAction::Exit
        {
            return Ok(());
        }

        timers.sync_render_deadline(&render_dmg)?;

        if select_bias == ClientSessionSelectBias::Request {
            tokio::select! {
                biased;
                _ = timers.heartbeat.tick() => {
                    if self::handle_session_runtime_timer_message(
                        SessionRuntimeTimerMessage::HeartbeatTick,
                        event_writer,
                        state,
                        &mut timers,
                        &mut heartbeat,
                        &mut render_dmg,
                    ).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                () = timers.render_sleep.as_mut() => {
                    if self::handle_session_runtime_timer_message(
                        SessionRuntimeTimerMessage::RenderDeadlineReached,
                        event_writer,
                        state,
                        &mut timers,
                        &mut heartbeat,
                        &mut render_dmg,
                    ).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                () = timers.cmd_handoff_sample.as_mut() => {
                    if self::handle_session_runtime_timer_message(
                        SessionRuntimeTimerMessage::CmdHandoffSampleReady,
                        event_writer,
                        state,
                        &mut timers,
                        &mut heartbeat,
                        &mut render_dmg,
                    ).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                () = timers.output_activity_sample.as_mut() => {
                    if crate::screen_render::handle_output_activity_sample(&mut timers, event_writer, state, &mut render_dmg).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                request = request_reader.recv_request() => {
                    let message = SessionClientMessage::from_request(request?);
                    if crate::request_router::handle_client_message(message, event_writer, state, &mut timers, &mut heartbeat, &mut render_dmg).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                    select_bias = ClientSessionSelectBias::Output;
                },
                event = pty_event_receiver.recv() => {
                    select_bias = ClientSessionSelectBias::Request;
                    if crate::pty_output::handle_pane_output_message(event, event_writer, state, &mut timers, &mut render_dmg).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
            }
        } else {
            tokio::select! {
                biased;
                _ = timers.heartbeat.tick() => {
                    if self::handle_session_runtime_timer_message(
                        SessionRuntimeTimerMessage::HeartbeatTick,
                        event_writer,
                        state,
                        &mut timers,
                        &mut heartbeat,
                        &mut render_dmg,
                    ).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                () = timers.render_sleep.as_mut() => {
                    if self::handle_session_runtime_timer_message(
                        SessionRuntimeTimerMessage::RenderDeadlineReached,
                        event_writer,
                        state,
                        &mut timers,
                        &mut heartbeat,
                        &mut render_dmg,
                    ).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                () = timers.cmd_handoff_sample.as_mut() => {
                    if self::handle_session_runtime_timer_message(
                        SessionRuntimeTimerMessage::CmdHandoffSampleReady,
                        event_writer,
                        state,
                        &mut timers,
                        &mut heartbeat,
                        &mut render_dmg,
                    ).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                () = timers.output_activity_sample.as_mut() => {
                    if crate::screen_render::handle_output_activity_sample(&mut timers, event_writer, state, &mut render_dmg).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                event = pty_event_receiver.recv() => {
                    // Output gets one turn, then client requests get first chance so detach/pong cannot starve.
                    select_bias = ClientSessionSelectBias::Request;
                    if crate::pty_output::handle_pane_output_message(event, event_writer, state, &mut timers, &mut render_dmg).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                },
                request = request_reader.recv_request() => {
                    let message = SessionClientMessage::from_request(request?);
                    if crate::request_router::handle_client_message(message, event_writer, state, &mut timers, &mut heartbeat, &mut render_dmg).await? == ClientSessionFlow::Disconnect {
                        return Ok(());
                    }
                    select_bias = ClientSessionSelectBias::Output;
                },
            }
        }
    }
}

async fn handle_session_runtime_timer_message(
    message: SessionRuntimeTimerMessage,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    heartbeat: &mut impl HeartbeatStatus,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    match message {
        SessionRuntimeTimerMessage::HeartbeatTick => {
            crate::client::heartbeat::send_if_idle(event_writer, state.config.client_write_timeout, heartbeat).await
        }
        SessionRuntimeTimerMessage::RenderDeadlineReached => {
            let flow = crate::screen_render::flush_render_diff(event_writer, state, render_dmg).await?;
            // `Sleep` stays ready after it fires. Complete the frame immediately so the one-shot wakeup is disabled
            // and the next dirty frame is rate-limited from this render attempt.
            timers.complete_render_frame()?;

            Ok(flow)
        }
        SessionRuntimeTimerMessage::CmdHandoffSampleReady => {
            crate::screen_render::handle_cmd_handoff_sample(timers, event_writer, state, render_dmg).await
        }
    }
}

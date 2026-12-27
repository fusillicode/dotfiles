use std::fmt::Write as _;

use muxr_core::ClientKey;
use muxr_core::ClientRequest;
use muxr_core::PaneId;
use muxr_core::ServerError;
use muxr_core::ServerEvent;

use crate::client::lifecycle;
use crate::client::session;
use crate::client::session::ClientSessionState;
use crate::client::timers::ClientTimers;
use crate::keyboard_input::ClientCmd;
use crate::keyboard_input::KeyResolution;
use crate::keyboard_input::TabCmd;
use crate::pane::close;
use crate::pane::close::ClosePaneClientOutcome;
use crate::pane::focus;
use crate::pane::focus::PaneFocusClientOutcome;
use crate::pane::focus::PaneFocusRender;
use crate::pane::fullscreen;
use crate::pane::input;
use crate::pane::input::PaneInputOutcome;
use crate::pane::mouse;
use crate::pane::mouse::PaneMouseClientOutcome;
use crate::pane::resize;
use crate::pane::resize::PaneResizeClientOutcome;
use crate::pane::resize::PaneResizeRender;
use crate::pane::scroll;
use crate::pane::scroll::PaneScrollLineRequestOutcome;
use crate::pane::split;
use crate::pane::split::PaneSplitClientOutcome;
use crate::render_state::ClientRenderDmg;
use crate::render_state::ClientSessionFlow;
use crate::render_state::PaneInputRenderPriority;
use crate::scrollback_editor::ScrollbackEditorOpenClientOutcome;
use crate::session::delete;
use crate::session::runtime::SessionClientMessage;
use crate::state::persisted;
use crate::tab::create;
use crate::tab::create::TabCreateClientOutcome;
use crate::tab::focus::TabFocusClientOutcome;
use crate::tab::r#move;

pub async fn handle_client_message(
    message: SessionClientMessage,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    heartbeat: &mut impl crate::client::heartbeat::HeartbeatStatus,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    let request = match message {
        SessionClientMessage::ClientDisconnected => return Ok(ClientSessionFlow::Disconnect),
        SessionClientMessage::Request(request) => request,
    };

    match handle_client_request(request, event_writer, state, timers, heartbeat, render_dmg).await {
        Err(error) if error.current_context_as_any().is::<crate::pty::UnavailablePaneCwd>() => {
            // Spawn rolled back the layout. A file link may still have focused its source pane.
            tracing::warn!(kind = "pane_cwd_unavailable", %error, "Cannot open pane in unavailable directory");

            crate::screen_render::send_layout_and_render_diff(event_writer, state).await
        }
        result => result,
    }
}

async fn handle_client_request(
    request: ClientRequest,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    heartbeat: &mut impl crate::client::heartbeat::HeartbeatStatus,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    match request {
        ClientRequest::Detach => send_detached_event(event_writer, state, timers).await,
        ClientRequest::DeleteSession => {
            delete::handle_client_delete(event_writer, state.delete_sessions, state.config.client_write_timeout)
                .await?;

            Ok(ClientSessionFlow::Disconnect)
        }
        ClientRequest::Input(bytes) => {
            let outcome = input::handle_client_input(&bytes, state)?;

            apply_pane_input_outcome(&outcome, timers, render_dmg)
        }
        ClientRequest::Paste(bytes) => {
            let outcome = input::handle_client_paste(&bytes, state)?;

            apply_pane_input_outcome(&outcome, timers, render_dmg)
        }
        ClientRequest::Key(key) => handle_key_request(key, event_writer, state, timers, render_dmg).await,
        ClientRequest::OpenFile {
            pane_id,
            path,
            line,
            column,
        } => handle_open_file_request(pane_id, &path, line, column, event_writer, state).await,
        ClientRequest::Mouse(event) => {
            apply_pane_mouse_outcome(
                mouse::handle_mouse_event_client_request(event, state)?,
                event_writer,
                state,
                timers,
                render_dmg,
            )
            .await
        }
        ClientRequest::ScrollPaneLineAt { position, direction } => {
            apply_pane_scroll_line_outcome(
                scroll::handle_scroll_pane_line_client_request(position, direction, state)?,
                event_writer,
                state,
                timers,
                render_dmg,
            )
            .await
        }
        ClientRequest::FocusPaneAt(position) => {
            apply_pane_focus_outcome(
                focus::handle_focus_pane_at_client_request(position, state)?,
                event_writer,
                state,
            )
            .await
        }
        ClientRequest::FocusTab(tab_id) => {
            apply_tab_focus_outcome(
                crate::tab::focus::handle_focus_tab_client_request(tab_id, state)?,
                event_writer,
                state,
            )
            .await
        }
        ClientRequest::Resize(size) => {
            state.terminal_size = size;

            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
        ClientRequest::RenderResync => crate::screen_render::send_layout_and_baseline(event_writer, state).await,
        ClientRequest::Ping => crate::event_writer::send_event_with_timeout(
            event_writer,
            &ServerEvent::Pong,
            state.config.client_write_timeout,
        )
        .await
        .map(|outcome| outcome.session_flow()),
        ClientRequest::Pong => {
            heartbeat.acknowledge();

            Ok(ClientSessionFlow::Continue)
        }
        request @ ClientRequest::Attach(_) => {
            let _sent = crate::event_writer::send_event_with_timeout(
                event_writer,
                &ServerEvent::Error(ServerError::unexpected_request(request)),
                state.config.client_write_timeout,
            )
            .await?;

            Ok(ClientSessionFlow::Disconnect)
        }
    }
}

async fn handle_open_file_request(
    source_pane_id: PaneId,
    path: &str,
    line: Option<u32>,
    column: Option<u32>,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    if state.scrollback_editor.is_some() || !state.layout.active_tab()?.contains_pane(source_pane_id) {
        return Ok(ClientSessionFlow::Continue);
    }

    let fullscreen_visible = state.pane_fullscreen.visible_pane_id(state.layout)?.is_some();

    let route = if fullscreen_visible {
        // A fullscreen sibling is hidden from the click target. Preserve it and create the new editor beside the pane
        // that received the click; focusing the hidden sibling would silently leave fullscreen mode.
        crate::client::session::OpenFilePaneRoute::NewRightSplit
    } else {
        state.open_file_pane_route(source_pane_id)?
    };

    match route {
        crate::client::session::OpenFilePaneRoute::ExistingNvim(editor_pane_id) => {
            state.focus_pane_for_open_file(editor_pane_id)?;

            if crate::screen_render::send_layout_and_baseline(event_writer, state).await?
                == ClientSessionFlow::Disconnect
            {
                return Ok(ClientSessionFlow::Disconnect);
            }

            state
                .runtimes
                .handle(editor_pane_id)?
                .write_input(&nvim_edit_input(path, line, column))?;

            return Ok(ClientSessionFlow::Continue);
        }
        crate::client::session::OpenFilePaneRoute::NewRightSplit => {}
    }

    state.focus_pane_for_open_file(source_pane_id)?;
    let split = split::handle_split_pane_cmd_client(crate::pane::split::PaneSplitAxis::Vertical, state)?;
    let new_pane_id = split.new_pane_id;

    if apply_pane_split_outcome(split, event_writer, state).await? == ClientSessionFlow::Disconnect {
        return Ok(ClientSessionFlow::Disconnect);
    }

    state
        .runtimes
        .handle(new_pane_id)?
        .write_input(nvim_shell_command(path, line, column).as_bytes())?;

    Ok(ClientSessionFlow::Continue)
}

fn nvim_edit_input(path: &str, line: Option<u32>, column: Option<u32>) -> Vec<u8> {
    let mut command = format!(
        "\x1b:silent! execute 'edit ' . fnameescape('{}')",
        self::vimscript_quote(path)
    );

    if let Some(line) = line {
        let column = column.unwrap_or(1);
        let _ = write!(command, " | call cursor({line},{column})");
    } else if let Some(column) = column {
        let _ = write!(command, " | call cursor(1,{column})");
    }

    command.push('\r');

    command.into_bytes()
}

fn nvim_shell_command(path: &str, line: Option<u32>, column: Option<u32>) -> String {
    let location = match (line, column) {
        (Some(line), Some(column)) => format!("+call cursor({line},{column})"),
        (Some(line), None) => format!("+{line}"),
        (None, Some(column)) => format!("+call cursor(1,{column})"),
        (None, None) => String::new(),
    };

    let mut command = String::from("nvim");

    if !location.is_empty() {
        command.push(' ');
        command.push_str(&shell_quote(&location));
    }

    command.push_str(" -- ");
    command.push_str(&shell_quote(path));
    command.push('\n');

    command
}

fn shell_quote(raw: &str) -> String {
    if raw.is_empty() {
        return "''".to_owned();
    }

    if raw.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'/' | b'.' | b'_' | b'-' | b':' | b'+' | b'=' | b',' | b'@' | b'%'
            )
    }) {
        return raw.to_owned();
    }

    format!("'{}'", raw.replace('\'', "'\\''"))
}

fn vimscript_quote(raw: &str) -> String {
    raw.replace('\'', "''")
}

fn apply_pane_input_outcome(
    outcome: &PaneInputOutcome,
    timers: &mut ClientTimers,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    apply_pane_input_timers(outcome, timers, render_dmg)?;

    Ok(ClientSessionFlow::Continue)
}

fn apply_pane_input_timers(
    outcome: &PaneInputOutcome,
    timers: &mut ClientTimers,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<()> {
    render_dmg.include_signal(&outcome.render_signal);

    if outcome.render_priority == PaneInputRenderPriority::Interactive {
        timers.record_interactive_input()?;
    }

    if let Some(pane_id) = outcome.cmd_handoff_pane_id {
        timers.schedule_cmd_handoff_sample(pane_id)?;
    }

    if outcome.render_signal.deadline_sync() == crate::render_state::PaneRenderDeadlineSync::Sync {
        timers.sync_render_deadline(render_dmg)?;
    }

    Ok(())
}

async fn apply_pane_scroll_line_outcome(
    outcome: PaneScrollLineRequestOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &ClientSessionState<'_>,
    timers: &mut ClientTimers,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    let PaneScrollLineRequestOutcome { event, render_signal } = outcome;
    render_dmg.include_signal(&render_signal);
    timers.sync_render_deadline(render_dmg)?;

    crate::event_writer::send_event_with_timeout(event_writer, &event, state.config.client_write_timeout)
        .await
        .map(|outcome| outcome.session_flow())
}

async fn apply_pane_mouse_outcome(
    outcome: PaneMouseClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    let PaneMouseClientOutcome { focus, render_signal } = outcome;

    render_dmg.include_signal(&render_signal);

    if render_signal.deadline_sync() == crate::render_state::PaneRenderDeadlineSync::Sync {
        timers.sync_render_deadline(render_dmg)?;
    }

    apply_pane_focus_outcome(focus, event_writer, state).await
}

async fn apply_pane_focus_outcome(
    outcome: PaneFocusClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    let PaneFocusClientOutcome::Focused { render } = outcome else {
        return Ok(ClientSessionFlow::Continue);
    };

    match render {
        PaneFocusRender::ResizePanesAndRender => {
            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
        PaneFocusRender::SendLayoutAndRenderDiff => {
            crate::screen_render::send_layout_and_render_diff(event_writer, state).await
        }
    }
}

async fn send_detached_event(
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
) -> rootcause::Result<ClientSessionFlow> {
    restore_scrollback_editor_without_render(state, timers)?;

    // A detach can arrive before the delayed output sample.
    let changed = state.runtimes.sync_layout_cwds(state.layout);
    persisted::save_cwd_changes(&state.config.paths, state.layout, changed);

    lifecycle::record_detach_ack_send_failure(
        crate::event_writer::send_lifecycle_event_failure(
            event_writer,
            &ServerEvent::Detached,
            state.config.client_write_timeout,
        )
        .await,
    );

    Ok(ClientSessionFlow::Disconnect)
}

async fn handle_key_request(
    key: ClientKey,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    match crate::keyboard_input::resolve_key(&state.config.user_config.keybindings, state.input_mode, &key) {
        KeyResolution::Cmd { cmd, next_mode } => {
            state.input_mode = next_mode;

            handle_cmd_request(cmd, event_writer, state, timers).await
        }
        KeyResolution::Raw => apply_pane_input_outcome(&input::handle_client_key(&key, state)?, timers, render_dmg),
    }
}

async fn handle_cmd_request(
    cmd: ClientCmd,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
) -> rootcause::Result<ClientSessionFlow> {
    let editor_activity = if state.scrollback_editor.is_some() {
        crate::scrollback_editor::ScrollbackEditorActivity::Active
    } else {
        crate::scrollback_editor::ScrollbackEditorActivity::Inactive
    };

    let cmd = match crate::scrollback_editor::ScrollbackEditorCmdAction::from_cmd(cmd, editor_activity) {
        crate::scrollback_editor::ScrollbackEditorCmdAction::Ignore => {
            // The editor pane is attached-client-local. Muxr layout shortcuts are blocked while it is active so they
            // cannot create temporary panes/runtimes that disappear from the restored real layout.
            return Ok(ClientSessionFlow::Continue);
        }
        crate::scrollback_editor::ScrollbackEditorCmdAction::Restore => {
            let previous_pane = state.layout.active_pane_id()?;
            crate::scrollback_editor::write_focus_lost_if_live(state.scrollback_editor.as_ref(), state.runtimes)?;
            restore_scrollback_editor_without_render(state, timers)?;
            focus::write_active_pane_focus_events(previous_pane, state)?;

            return crate::screen_render::resize_panes_and_render(event_writer, state).await;
        }
        crate::scrollback_editor::ScrollbackEditorCmdAction::Run(cmd) => cmd,
    };

    match cmd {
        ClientCmd::Tab(cmd) => handle_tab_cmd_request(cmd, event_writer, state).await,
        ClientCmd::SplitPane(split_axis) => {
            apply_pane_split_outcome(
                split::handle_split_pane_cmd_client(split_axis, state)?,
                event_writer,
                state,
            )
            .await
        }
        ClientCmd::ClosePane => {
            apply_pane_close_outcome(close::handle_close_pane_cmd_client(state)?, event_writer, state, timers).await
        }
        ClientCmd::ResizePane(direction) => {
            apply_pane_resize_outcome(
                resize::handle_resize_pane_cmd_client(direction, state)?,
                event_writer,
                state,
            )
            .await
        }
        ClientCmd::OpenScrollbackEditor => {
            apply_scrollback_editor_open_outcome(
                crate::scrollback_editor::handle_open_client_request(
                    state.config.user_config.scrollback.dump_style,
                    state,
                )?,
                event_writer,
                state,
            )
            .await
        }
        ClientCmd::FocusPane(direction) => {
            apply_pane_focus_outcome(
                focus::handle_focus_pane_cmd_client(direction, state)?,
                event_writer,
                state,
            )
            .await
        }
        ClientCmd::EnterResizeMode => {
            apply_pane_resize_outcome(resize::handle_enter_resize_mode_cmd_client(state), event_writer, state).await
        }
        ClientCmd::ExitMode => {
            apply_pane_resize_outcome(resize::handle_exit_resize_mode_cmd_client(), event_writer, state).await
        }
        ClientCmd::TogglePaneFullscreen => {
            fullscreen::handle_toggle_active_pane_cmd_client(state)?;

            // Zero-field outcomes are intentionally avoided: fullscreen exposes no shell data, and always redraws.
            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
    }
}

fn restore_scrollback_editor_without_render(
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
) -> rootcause::Result<()> {
    if let Some(editor_pane_id) = crate::scrollback_editor::restore_without_render(state)?.editor_pane_id {
        session::remove_pane_from_client_state(state, timers, editor_pane_id)?;
    }

    Ok(())
}

async fn apply_scrollback_editor_open_outcome(
    outcome: ScrollbackEditorOpenClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    match outcome {
        ScrollbackEditorOpenClientOutcome::AlreadyOpen => Ok(ClientSessionFlow::Continue),
        ScrollbackEditorOpenClientOutcome::Opened {
            editor,
            editor_pane_id,
            previous_pane,
        } => {
            if let Err(error) = session::attach_pane_sink_to_state(state, editor_pane_id) {
                crate::scrollback_editor::rollback_open_client_request(state, editor)?;

                return Err(error);
            }

            state.scrollback_editor = Some(editor);
            focus::write_active_pane_focus_events(previous_pane, state)?;

            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
    }
}

async fn apply_pane_split_outcome(
    outcome: PaneSplitClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    let PaneSplitClientOutcome {
        new_pane_id,
        previous_pane,
    } = outcome;

    session::attach_pane_sink_to_state(state, new_pane_id)?;
    focus::write_active_pane_focus_events(previous_pane, state)?;

    crate::screen_render::resize_panes_and_render(event_writer, state).await
}

async fn apply_pane_close_outcome(
    outcome: ClosePaneClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
) -> rootcause::Result<ClientSessionFlow> {
    // `remove_pane_from_client_state` is the client cleanup boundary for sink guards, tracked state, and handoff
    // timers. pane_close reports which pane disappeared; this layer owns the attached-client resources.
    match outcome {
        ClosePaneClientOutcome::Final { pane_id } => {
            session::remove_pane_from_client_state(state, timers, pane_id)?;

            send_detached_event(event_writer, state, timers).await
        }
        ClosePaneClientOutcome::Removed { pane_id, previous_pane } => {
            session::remove_pane_from_client_state(state, timers, pane_id)?;
            focus::write_active_pane_focus_events(previous_pane, state)?;

            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
    }
}

async fn apply_pane_resize_outcome(
    outcome: PaneResizeClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    match outcome {
        PaneResizeClientOutcome::Render {
            render: PaneResizeRender::ResizePanesAndRender,
        } => crate::screen_render::resize_panes_and_render(event_writer, state).await,
        PaneResizeClientOutcome::Render {
            render: PaneResizeRender::SendLayoutAndBaseline,
        } => crate::screen_render::send_layout_and_baseline(event_writer, state).await,
        PaneResizeClientOutcome::Unchanged => Ok(ClientSessionFlow::Continue),
    }
}

async fn handle_tab_cmd_request(
    cmd: TabCmd,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    // Tab moves only reorder and redraw. Create/focus carry pane ids for sinks, focus events.
    match cmd {
        TabCmd::Create => {
            apply_tab_create_outcome(create::handle_create_tab_cmd_client(state)?, event_writer, state).await
        }
        TabCmd::FocusAt(tab_index) => {
            apply_tab_focus_outcome(
                crate::tab::focus::handle_focus_tab_at_index_cmd_client(tab_index, state)?,
                event_writer,
                state,
            )
            .await
        }
        TabCmd::FocusPrevious => {
            apply_tab_focus_outcome(
                crate::tab::focus::handle_focus_previous_tab_cmd_client(state)?,
                event_writer,
                state,
            )
            .await
        }
        TabCmd::FocusNext => {
            apply_tab_focus_outcome(
                crate::tab::focus::handle_focus_next_tab_cmd_client(state)?,
                event_writer,
                state,
            )
            .await
        }
        TabCmd::MovePrevious => {
            r#move::handle_move_active_tab_previous_cmd_client(state)?;

            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
        TabCmd::MoveNext => {
            r#move::handle_move_active_tab_next_cmd_client(state)?;

            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
    }
}

async fn apply_tab_create_outcome(
    outcome: TabCreateClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    let TabCreateClientOutcome {
        new_pane_id,
        previous_pane,
    } = outcome;

    session::attach_pane_sink_to_state(state, new_pane_id)?;
    focus::write_active_pane_focus_events(previous_pane, state)?;

    crate::screen_render::resize_panes_and_render(event_writer, state).await
}

async fn apply_tab_focus_outcome(
    outcome: TabFocusClientOutcome,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<ClientSessionFlow> {
    match outcome {
        TabFocusClientOutcome::Render { previous_pane } => {
            focus::write_active_pane_focus_events(previous_pane, state)?;

            crate::screen_render::resize_panes_and_render(event_writer, state).await
        }
        TabFocusClientOutcome::Unchanged => Ok(ClientSessionFlow::Continue),
    }
}

#[cfg(test)]
mod tests {

    use test_that::prelude::*;

    use super::*;
    use crate::pane::cmd::NvimState;
    use crate::pane::cmd::PaneCmdObservation;
    use crate::pane::cmd::PaneProcess;
    use crate::render_state::PaneRenderSignal;

    #[tokio::test(start_paused = true)]
    async fn test_apply_pane_input_timers_when_input_is_interactive_shortens_pending_bulk_render_deadline()
    -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        timers.complete_render_frame()?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        let bulk_deadline = timers.render_sleep.deadline();
        let mut render_dmg = ClientRenderDmg::Full;

        apply_pane_input_timers(
            &PaneInputOutcome {
                cmd_handoff_pane_id: None,
                render_priority: PaneInputRenderPriority::Interactive,
                render_signal: PaneRenderSignal::DeadlineOnly,
            },
            &mut timers,
            &mut render_dmg,
        )?;

        assert_that!(timers.render_sleep.deadline(), lt(bulk_deadline));
        assert_that!(render_dmg, eq(ClientRenderDmg::Full));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_apply_pane_input_timers_when_input_is_not_interactive_keeps_pending_bulk_render_deadline()
    -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        timers.complete_render_frame()?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        let bulk_deadline = timers.render_sleep.deadline();
        let mut render_dmg = ClientRenderDmg::Full;

        apply_pane_input_timers(
            &PaneInputOutcome {
                cmd_handoff_pane_id: None,
                render_priority: PaneInputRenderPriority::Bulk,
                render_signal: PaneRenderSignal::DeadlineOnly,
            },
            &mut timers,
            &mut render_dmg,
        )?;

        assert_that!(timers.render_sleep.deadline(), eq(bulk_deadline));
        assert_that!(render_dmg, eq(ClientRenderDmg::Full));

        Ok(())
    }

    #[test]
    fn test_observation_is_nvim_when_nvim_is_leader_or_group_member_returns_true() {
        assert_that!(self::fg_tracked_process("nvim").nvim_state(), eq(NvimState::Running));
        assert_that!(
            crate::pane::cmd::PaneCmdObservation::FgCmd(crate::pane::cmd::FgCmd::from_test_group(
                42,
                Some(PaneProcess {
                    name: Some("zsh".to_owned()),
                    path: None,
                    pid: 42,
                }),
                Ok(vec![PaneProcess {
                    name: Some("nvim".to_owned()),
                    path: None,
                    pid: 43,
                }]),
            ))
            .nvim_state(),
            eq(NvimState::Running)
        );
    }

    #[test]
    fn test_observation_is_nvim_when_nvim_is_not_observed_returns_false() {
        assert_that!(self::fg_tracked_process("vim").nvim_state(), eq(NvimState::NotRunning));
        assert_that!(
            crate::pane::cmd::PaneCmdObservation::Shell.nvim_state(),
            eq(NvimState::NotRunning)
        );
    }

    #[test]
    fn test_nvim_edit_input_when_path_and_location_are_supplied_escapes_and_positions_cursor() {
        assert_that!(
            String::from_utf8(self::nvim_edit_input("src/O'Reilly.rs", Some(42), Some(7))).expect("valid nvim input"),
            eq("\u{1b}:silent! execute 'edit ' . fnameescape('src/O''Reilly.rs') | call cursor(42,7)\r".to_owned(),)
        );
    }

    #[test]
    fn test_nvim_shell_command_when_path_and_location_are_supplied_shell_quotes_arguments() {
        assert_that!(
            self::nvim_shell_command("src/a file.rs", Some(42), Some(7)),
            eq("nvim '+call cursor(42,7)' -- 'src/a file.rs'\n".to_owned())
        );
    }

    fn fg_tracked_process(executable: &str) -> PaneCmdObservation {
        PaneCmdObservation::FgCmd(crate::pane::cmd::FgCmd::from_test_cmd(PaneProcess {
            name: Some(executable.to_owned()),
            path: None,
            pid: 42,
        }))
    }
}

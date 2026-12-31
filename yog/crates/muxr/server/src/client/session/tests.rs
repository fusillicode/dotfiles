use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use muxr_config::ProcessMatcher;
use muxr_config::TrackedProcess;
use muxr_config::TrackedProcessId;
use muxr_core::ClientKey;
use muxr_core::ClientKeyCode;
use muxr_core::ClientKeyModifiers;
use muxr_core::ClientRequest;
use muxr_core::PaneId;
use muxr_core::TerminalSize;
use muxr_core::TrackedProcessState;
use muxr_transport::ClientConnection;
use muxr_transport::ServerListener;
use test_that::prelude::*;

use crate::client::session::*;
use crate::pane::cmd::PaneCmdObservation;
use crate::pane::cmd::PaneCmdSnapshot;
use crate::pane::cmd::PaneProcess;
use crate::pane::split::PaneSplitAxis;
use crate::pty::ForegroundChange;
use crate::pty::ShellCmd;
use crate::session::start_seed::SessionStartSeed;
use crate::state::PaneTreeRightPane;
use crate::state::SessionMetadata;
use crate::terminal::TerminalSnapshot;

mod tracked_process;

const TEST_RUNTIME_READY_TIMEOUT: Duration = Duration::from_secs(5);

#[rstest::rstest]
#[case::running_right_nvim(true, NvimState::Running, true)]
#[case::right_pane_without_nvim(true, NvimState::NotRunning, false)]
#[case::right_pane_with_unknown_state(true, NvimState::Unknown, false)]
#[case::missing_right_pane(false, NvimState::Running, false)]
fn test_open_file_pane_route_reuses_only_a_running_right_nvim_pane(
    #[case] has_right_pane: bool,
    #[case] nvim_state: NvimState,
    #[case] reuses_right_pane: bool,
) -> rootcause::Result<()> {
    let right_pane_id = PaneId::new(2)?;
    let right_pane = has_right_pane.then_some(PaneTreeRightPane::Pane(right_pane_id));

    test_that::assert_that!(
        self::open_file_pane_route_for_right_pane(right_pane.unwrap_or(PaneTreeRightPane::Missing), nvim_state),
        eq(if reuses_right_pane {
            OpenFilePaneRoute::ExistingNvim(right_pane_id)
        } else {
            OpenFilePaneRoute::NewRightSplit
        })
    );

    Ok(())
}

#[tokio::test]
async fn test_pty_event_bridge_forwards_events_in_order_and_stops_when_async_receiver_drops() -> rootcause::Result<()> {
    let (pty_event_sender, pty_event_receiver) = crate::client::session::tests::pty_event_channel();
    let (async_pty_sender, mut async_pty_receiver) = tokio::sync::mpsc::channel(PANE_OUTPUT_EVENT_CHANNEL_LIMIT);
    let (bridge_done_sender, bridge_done_receiver) = mpsc::channel();

    let bridge_handle = thread::spawn(move || {
        crate::client::session::tests::forward_pty_events_to_async(&pty_event_receiver, &async_pty_sender);
        let _sent = bridge_done_sender.send(());
    });

    test_that::assert_that!(
        pty_event_sender.send_timeout(PtyEvent::OutputReady, Duration::from_secs(1)),
        ok(eq(()))
    );
    test_that::assert_that!(
        pty_event_sender.send_timeout(PtyEvent::Exited, Duration::from_secs(1)),
        ok(eq(()))
    );

    test_that::assert_that!(
        self::recv_pty_bridge_event(&mut async_pty_receiver, "output ready").await?,
        eq(SessionPaneOutputMessage::PaneOutputReady)
    );
    test_that::assert_that!(
        self::recv_pty_bridge_event(&mut async_pty_receiver, "exited").await?,
        eq(SessionPaneOutputMessage::PaneExited)
    );

    drop(async_pty_receiver);

    test_that::assert_that!(
        pty_event_sender.send_timeout(PtyEvent::OutputReady, Duration::from_secs(1)),
        ok(eq(()))
    );

    bridge_done_receiver
        .recv_timeout(Duration::from_secs(1))
        .map_err(|error| report!("PTY event bridge did not stop after async receiver drop").attach(error))?;

    bridge_handle
        .join()
        .map_err(|_| report!("PTY event bridge test thread panicked"))?;

    Ok(())
}

#[tokio::test(start_paused = true)]
async fn test_handle_pane_output_message_when_batch_reap_removes_panes_drops_client_resources() -> rootcause::Result<()>
{
    let tempdir = tempfile::tempdir()?;
    let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let mut layout = layout(&config)?;
    let first_exited_pane = PaneId::new(1)?;
    let second_exited_pane = PaneId::new(2)?;
    let surviving_pane = PaneId::new(3)?;
    layout.split_active_pane(config.user_config.layout, metadata("sh", 3), PaneSplitAxis::Horizontal)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    for pane_id in [first_exited_pane, second_exited_pane, surviving_pane] {
        pane_tracked_processes.observe_pane_cmd(config.user_config.as_ref(), pane_id, &fg_tracked_process("claude"));
    }

    let mut timers = ClientTimers::new(&config)?;
    timers.schedule_cmd_handoff_sample(first_exited_pane)?;
    timers.schedule_cmd_handoff_sample(second_exited_pane)?;
    timers.schedule_cmd_handoff_sample(surviving_pane)?;
    timers.schedule_output_activity_samples(&[first_exited_pane, second_exited_pane, surviving_pane])?;

    let mut runtimes = spawn_resized_runtimes(&config, &layout, &terminal_size)?;

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::pty_event_channel();

    let mut sink_guards =
        crate::client::session::attach_pane_sinks(&runtimes, &pty_event_sender, &config, &pane_tracked_processes)?;

    runtimes.handle(first_exited_pane)?.write_input(b"exit\n")?;
    runtimes.handle(second_exited_pane)?.write_input(b"exit\n")?;
    wait_for_pane_exit(&runtimes, first_exited_pane)?;
    wait_for_pane_exit(&runtimes, second_exited_pane)?;

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    let mut render_dmg = ClientRenderDmg::Clean;

    let keep_attached = crate::pty_output::handle_pane_output_message(
        Some(SessionPaneOutputMessage::PaneExited),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut render_dmg,
    )
    .await?;

    let sink_guard_pane_ids = state.sink_guards.iter().map(|sink| sink.pane_id).collect::<Vec<_>>();
    let snapshot = state.pane_tracked_processes.snapshot(state.layout);
    let tracked_process_pane_ids = snapshot.pane_ids().collect::<Vec<_>>();

    let removed_tracked_processes = (
        state.pane_tracked_processes.remove_pane(first_exited_pane),
        state.pane_tracked_processes.remove_pane(second_exited_pane),
    );

    tokio::time::advance(Duration::from_millis(500)).await;

    // Batch reap returns every removed pane; this end-to-end assertion keeps all related client resources in sync.
    test_that::assert_that!(
        (
            keep_attached,
            state.layout.pane_ids(),
            state.runtimes.pane_ids(),
            sink_guard_pane_ids,
            tracked_process_pane_ids,
            removed_tracked_processes,
            snapshot.tracked_process_state(surviving_pane),
            timers.take_cmd_handoff_sample_panes()?,
            timers.take_due_samples()?,
        ),
        eq((
            ClientSessionFlow::Continue,
            vec![surviving_pane],
            vec![surviving_pane],
            vec![surviving_pane],
            vec![surviving_pane],
            (ForegroundChange::Unchanged, ForegroundChange::Unchanged),
            TrackedProcessState::Seen,
            vec![surviving_pane],
            crate::client::timers::PaneSamples {
                activity: vec![surviving_pane],
                cwd: vec![surviving_pane],
            },
        ))
    );

    abort_client_drain(client_drain).await;

    Ok(())
}

#[tokio::test]
async fn test_create_tab_shortcut_when_reusing_fullscreen_tab_shows_both_panes_and_forks_only_in_focus()
-> rootcause::Result<()> {
    let TrackedCatRuntimeFixture {
        _tempdir,
        mut config,
        terminal_size,
        mut layout,
        pane_id,
        mut runtimes,
    } = tracked_cat_runtime_fixture()?;

    // Record each command the new shells receive without executing it or counting PTY echo.
    config.shell_cmd = ShellCmd::with_args(
        "/bin/sh",
        ["-c", r#"while IFS= read -r line; do printf 'got:%s\n' "$line"; done"#],
    )?;

    let sibling = layout.split_active_pane(config.user_config.layout, metadata("sh", 2), PaneSplitAxis::Vertical)?;
    runtimes.spawn_pane(sibling, "/tmp", &config, &terminal_size)?;
    layout.active_tab_mut()?.focus_pane(pane_id)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();
    let mut timers = ClientTimers::new(&config)?;

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    let (pty_event_sender, _pty_event_receiver) = pty_event_channel();
    let mut sink_guards = attach_pane_sinks(&runtimes, &pty_event_sender, &config, &pane_tracked_processes)?;

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &DeleteSessions::default(),
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    // Reproduce the fullscreen entry left behind when the last shell in a mirrored tab exits.
    state.layout.create_tab(&metadata("sh", 3))?;
    crate::pane::fullscreen::handle_toggle_active_pane_cmd_client(&mut state)?;
    state.layout.remove_tab_at(state.layout.active_tab_index()?)?;

    let flow = crate::request_router::handle_client_message(
        SessionClientMessage::Request(ClientRequest::Key(ClientKey {
            code: ClientKeyCode::Char('E'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: Vec::new(),
        })),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut None,
        &mut ClientRenderDmg::Clean,
    )
    .await?;

    test_that::assert_that!(flow, eq(ClientSessionFlow::Continue));
    test_that::assert_that!(state.layout.active_pane_id()?, eq(PaneId::new(3)?));

    let visible = state.pane_fullscreen.pane_layout(state.layout, &state.terminal_size)?;

    test_that::assert_that!(visible.regions().len(), eq(2));

    let mut counts = Vec::new();

    for id in state.layout.pane_ids() {
        // Wait for input queued after the shortcut before checking for missing or duplicate commands.
        let handle = state.runtimes.handle(id)?;
        handle.write_input(b"barrier\n")?;

        let (marker, command) = if id == pane_id {
            ("barrier", "codex fork")
        } else {
            ("got:barrier", "got:codex fork")
        };

        wait_for_runtime_snapshot_contains(state.runtimes, id, marker)?;
        let snapshot = handle.pane_render_snapshot(crate::terminal::TerminalSnapshotScope::Full)?;
        counts.push(snapshot_text(snapshot.terminal()).matches(command).count());
    }

    test_that::assert_that!(counts, eq(vec![0, 0, 1, 0]));

    abort_client_drain(client_drain).await;

    Ok(())
}

#[tokio::test(start_paused = true)]
async fn test_handle_client_message_when_close_pane_focuses_unseen_fallback_marks_seen() -> rootcause::Result<()> {
    let tempdir = tempfile::tempdir()?;
    let mut config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    config.shell_cmd = crate::server::test_helpers::shell_cmd("/bin/cat");
    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let mut layout = layout(&config)?;
    let active_pane_id = PaneId::new(1)?;
    let fallback_pane_id = PaneId::new(2)?;
    layout.active_tab_mut()?.focus_pane(active_pane_id)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    seed_fallback_attention(
        &config,
        &layout,
        &pane_tracked_processes,
        active_pane_id,
        fallback_pane_id,
    )?;

    let mut timers = ClientTimers::new(&config)?;
    timers.schedule_cmd_handoff_sample(active_pane_id)?;
    timers.schedule_cmd_handoff_sample(fallback_pane_id)?;

    let mut runtimes = spawn_resized_runtimes(&config, &layout, &terminal_size)?;

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::pty_event_channel();

    let mut sink_guards =
        crate::client::session::attach_pane_sinks(&runtimes, &pty_event_sender, &config, &pane_tracked_processes)?;

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    let mut heartbeat_started_at = None;
    let mut render_dmg = ClientRenderDmg::Clean;

    let keep_attached = crate::request_router::handle_client_message(
        SessionClientMessage::Request(ClientRequest::Key(ClientKey {
            code: ClientKeyCode::Char('W'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: Vec::new(),
        })),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut heartbeat_started_at,
        &mut render_dmg,
    )
    .await?;

    test_that::assert_that!(keep_attached, eq(ClientSessionFlow::Continue));
    test_that::assert_that!(state.layout.active_pane_id()?, eq(fallback_pane_id));

    let sink_guard_pane_ids = state.sink_guards.iter().map(|sink| sink.pane_id).collect::<Vec<_>>();
    let snapshot = state.pane_tracked_processes.snapshot(state.layout);
    let tracked_process_pane_ids = snapshot.pane_ids().collect::<Vec<_>>();
    let removed_tracked_process = state.pane_tracked_processes.remove_pane(active_pane_id);

    test_that::assert_that!(
        (
            state.layout.pane_ids(),
            state.runtimes.pane_ids(),
            sink_guard_pane_ids,
            tracked_process_pane_ids,
            removed_tracked_process,
            snapshot.tracked_process_state(fallback_pane_id),
            timers.take_cmd_handoff_sample_panes()?,
        ),
        eq((
            vec![fallback_pane_id],
            vec![fallback_pane_id],
            vec![fallback_pane_id],
            vec![fallback_pane_id],
            ForegroundChange::Unchanged,
            TrackedProcessState::Seen,
            vec![fallback_pane_id],
        ))
    );

    abort_client_drain(client_drain).await;

    Ok(())
}

#[tokio::test]
async fn test_open_file_request_when_render_writer_is_closed_in_new_split_returns_disconnect() -> rootcause::Result<()>
{
    let tempdir = tempfile::tempdir()?;
    let mut config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    config.shell_cmd = crate::server::test_helpers::shell_cmd("/bin/cat");
    let layout = SessionLayout::initial(&config.session, metadata("cat", 1))?;

    test_that::assert_that!(
        self::open_file_request_with_closed_writer(tempdir, config, layout).await?,
        eq(ClientSessionFlow::Disconnect)
    );

    Ok(())
}

#[tokio::test]
async fn test_open_file_request_without_nvim_creates_vertical_split_and_writes_nvim_command() -> rootcause::Result<()> {
    let tempdir = tempfile::tempdir()?;
    let path = tempdir.path().join("new-nvim-route.rs");

    open_file_request_without_nvim(tempdir, path, Some(42), Some(7), " '+call cursor(42,7)'").await
}

#[tokio::test]
async fn test_open_file_request_without_nvim_opens_directory_in_new_split() -> rootcause::Result<()> {
    let tempdir = tempfile::tempdir()?;
    let path = tempdir.path().join("new-nvim-directory");
    std::fs::create_dir(&path)?;

    open_file_request_without_nvim(tempdir, path, None, None, "").await
}

#[tokio::test]
async fn test_open_file_request_when_right_pane_is_not_nvim_splits_right() -> rootcause::Result<()> {
    let tempdir = tempfile::tempdir()?;
    let mut config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    config.shell_cmd = crate::server::test_helpers::shell_cmd("/bin/cat");
    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let mut layout = layout(&config)?;
    let source_pane_id = PaneId::new(1)?;
    let right_pane_id = PaneId::new(2)?;
    layout.active_tab_mut()?.focus_pane(source_pane_id)?;

    let _unrelated_pane_id = layout.split_active_pane(
        config.user_config.layout,
        metadata("cat", 3),
        crate::pane::split::PaneSplitAxis::Horizontal,
    )?;

    layout.active_tab_mut()?.focus_pane(source_pane_id)?;
    let new_pane_id = PaneId::new(4)?;
    let path = tempdir.path().join("right-pane.rs");

    let mut runtimes = PaneRuntimes::spawn_for_start_seed(
        &config,
        &SessionStartSeed {
            layout: layout.clone(),
            startup_cmds: Vec::new(),
        },
        &terminal_size,
        Arc::new(tokio::sync::Notify::new()),
    )?;

    crate::screen_render::resize_panes_to_layout(&layout, &runtimes, &terminal_size)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::pty_event_channel();
    let mut sink_guards = Vec::new();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    let mut timers = ClientTimers::new(&config)?;
    let mut heartbeat_started_at = None;
    let mut render_dmg = ClientRenderDmg::Clean;

    let keep_attached = crate::request_router::handle_client_message(
        SessionClientMessage::Request(ClientRequest::OpenFile {
            pane_id: source_pane_id,
            path: path
                .to_str()
                .ok_or_else(|| rootcause::report!("Temporary test file path is not UTF-8"))?
                .to_owned(),
            line: None,
            column: None,
        }),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut heartbeat_started_at,
        &mut render_dmg,
    )
    .await?;

    test_that::assert_that!(keep_attached, eq(ClientSessionFlow::Continue));
    test_that::assert_that!(state.layout.active_pane_id()?, eq(new_pane_id));
    test_that::assert_that!(state.layout.active_tab()?.pane_ids().len(), eq(4));

    let right_pane_snapshot = PaneCmdSnapshot::try_from(&runtimes.handle(right_pane_id)?)?;

    test_that::assert_that!(
        PaneCmdObservation::from(right_pane_snapshot).nvim_state(),
        eq(NvimState::NotRunning)
    );

    let expected_command = format!("nvim -- {}", self::utf8_path(&path)?);
    wait_for_runtime_snapshot_contains(&runtimes, new_pane_id, expected_command.trim_end())?;
    abort_client_drain(client_drain).await;

    Ok(())
}

#[tokio::test]
async fn test_open_file_request_when_source_is_fullscreen_preserves_hidden_sibling_and_splits_source()
-> rootcause::Result<()> {
    let tempdir = tempfile::tempdir()?;
    let mut config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    config.shell_cmd = crate::server::test_helpers::shell_cmd("/bin/cat");
    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let mut layout = layout(&config)?;
    let source_pane_id = PaneId::new(1)?;
    let editor_pane_id = PaneId::new(2)?;
    layout.active_tab_mut()?.focus_pane(source_pane_id)?;
    let path = tempdir.path().join("fullscreen-route.rs");

    let mut runtimes = PaneRuntimes::spawn_for_start_seed(
        &config,
        &SessionStartSeed {
            layout: layout.clone(),
            startup_cmds: Vec::new(),
        },
        &terminal_size,
        Arc::new(tokio::sync::Notify::new()),
    )?;

    crate::screen_render::resize_panes_to_layout(&layout, &runtimes, &terminal_size)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::pty_event_channel();
    let mut sink_guards = Vec::new();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    crate::pane::fullscreen::handle_toggle_active_pane_cmd_client(&mut state)?;

    test_that::assert_that!(
        state.pane_fullscreen.visible_pane_id(state.layout)?,
        eq(Some(source_pane_id))
    );

    let mut timers = ClientTimers::new(&config)?;
    let mut heartbeat_started_at = None;
    let mut render_dmg = ClientRenderDmg::Clean;

    let path = path
        .to_str()
        .ok_or_else(|| rootcause::report!("Temporary test file path is not UTF-8"))?;

    let keep_attached = crate::request_router::handle_client_message(
        SessionClientMessage::Request(ClientRequest::OpenFile {
            pane_id: source_pane_id,
            path: path.to_owned(),
            line: None,
            column: None,
        }),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut heartbeat_started_at,
        &mut render_dmg,
    )
    .await?;

    test_that::assert_that!(keep_attached, eq(ClientSessionFlow::Continue));
    test_that::assert_that!(state.pane_fullscreen.visible_pane_id(state.layout)?, none());
    test_that::assert_that!(state.layout.active_tab()?.pane_ids().len(), eq(3));

    let new_pane_id = state.layout.active_pane_id()?;

    test_that::assert_that!(new_pane_id, not(eq(source_pane_id)));
    test_that::assert_that!(new_pane_id, not(eq(editor_pane_id)));

    let expected_command = format!("nvim -- {path}");
    wait_for_runtime_snapshot_contains(&runtimes, new_pane_id, expected_command.trim_end())?;
    abort_client_drain(client_drain).await;

    Ok(())
}

struct TrackedCatRuntimeFixture {
    _tempdir: tempfile::TempDir,
    config: ServerConfig,
    terminal_size: TerminalSize,
    layout: SessionLayout,
    pane_id: PaneId,
    runtimes: PaneRuntimes,
}

impl TrackedCatRuntimeFixture {
    fn write_screen_text(&self, text: &str) -> rootcause::Result<()> {
        let output = format!("{text}\n");
        self.runtimes.handle(self.pane_id)?.write_input(output.as_bytes())?;

        let last_line = text
            .lines()
            .next_back()
            .ok_or_else(|| rootcause::report!("Expected status text"))?;

        wait_for_runtime_snapshot_contains(&self.runtimes, self.pane_id, last_line)
    }
}

#[test]
fn test_stage_tab_panes_when_second_directory_is_missing_releases_first_shell_and_sink() -> rootcause::Result<()> {
    let tempdir = tempfile::tempdir()?;
    let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    let mut layout = SessionLayout::initial(&config.session, metadata("sh", 1))?;
    let mut candidate = layout.clone();
    candidate.create_tab(&metadata("sh", 2))?;

    candidate.split_active_pane(
        config.user_config.layout,
        SessionMetadata {
            cwd: utf8_path(&tempdir.path().join("missing"))?.to_owned(),
            ..metadata("sh", 3)
        },
        PaneSplitAxis::Vertical,
    )?;

    let terminal_size = TerminalSize::new(80, 24)?;
    let mut runtimes = spawn_resized_runtimes(&config, &layout, &terminal_size)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();
    let (pty_event_sender, _receiver) = pty_event_channel();
    let mut sink_guards = attach_pane_sinks(&runtimes, &pty_event_sender, &config, &pane_tracked_processes)?;
    let mut render_worker = RenderWorker::default();
    let original = layout.clone();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &DeleteSessions::default(),
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout.snapshot()?,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    let result = state.stage_tab_panes(candidate.active_tab()?).map(drop);

    test_that::assert_that!(result, err(anything()));
    test_that::assert_that!(&*state.layout, eq(&original));
    test_that::assert_that!(state.runtimes.pane_ids(), eq(original.pane_ids()));
    test_that::assert_that!(
        state.sink_guards.iter().map(|sink| sink.pane_id).collect::<Vec<_>>(),
        eq(original.pane_ids())
    );
    test_that::assert_that!(config.paths.layout.exists(), eq(false));

    Ok(())
}

async fn recv_pty_bridge_event(
    async_pty_receiver: &mut tokio::sync::mpsc::Receiver<SessionPaneOutputMessage>,
    label: &str,
) -> rootcause::Result<SessionPaneOutputMessage> {
    // Bridge regressions should fail this test instead of leaving CI parked on an unbounded receive.
    tokio::time::timeout(Duration::from_secs(1), async_pty_receiver.recv())
        .await
        .map_err(|error| {
            report!("Timed out waiting for muxr pty bridge event")
                .attach(error)
                .attach(label.to_owned())
        })?
        .ok_or_else(|| report!("PTY event bridge closed before receiving event").attach(label.to_owned()))
}

async fn open_file_request_with_closed_writer(
    _tempdir: tempfile::TempDir,
    config: ServerConfig,
    mut layout: SessionLayout,
) -> rootcause::Result<ClientSessionFlow> {
    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let source_pane_id = PaneId::new(1)?;

    let mut runtimes = PaneRuntimes::spawn_for_start_seed(
        &config,
        &SessionStartSeed {
            layout: layout.clone(),
            startup_cmds: Vec::new(),
        },
        &terminal_size,
        Arc::new(tokio::sync::Notify::new()),
    )?;

    crate::screen_render::resize_panes_to_layout(&layout, &runtimes, &terminal_size)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    abort_client_drain(client_drain).await;
    render_worker.shutdown().await?;
    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::pty_event_channel();
    let mut sink_guards = Vec::new();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    let mut timers = ClientTimers::new(&config)?;
    let mut heartbeat_started_at = None;
    let mut render_dmg = ClientRenderDmg::Clean;

    crate::request_router::handle_client_message(
        SessionClientMessage::Request(ClientRequest::OpenFile {
            pane_id: source_pane_id,
            path: "/tmp/closed-writer.rs".to_owned(),
            line: None,
            column: None,
        }),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut heartbeat_started_at,
        &mut render_dmg,
    )
    .await
}

async fn open_file_request_without_nvim(
    tempdir: tempfile::TempDir,
    path: std::path::PathBuf,
    line: Option<u32>,
    column: Option<u32>,
    expected_location: &str,
) -> rootcause::Result<()> {
    let mut config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
    config.shell_cmd = crate::server::test_helpers::shell_cmd("/bin/cat");
    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let mut layout = SessionLayout::initial(&config.session, metadata("cat", 1))?;
    let source_pane_id = PaneId::new(1)?;
    let new_pane_id = PaneId::new(2)?;

    let mut runtimes = PaneRuntimes::spawn_for_start_seed(
        &config,
        &SessionStartSeed {
            layout: layout.clone(),
            startup_cmds: Vec::new(),
        },
        &terminal_size,
        Arc::new(tokio::sync::Notify::new()),
    )?;

    crate::screen_render::resize_panes_to_layout(&layout, &runtimes, &terminal_size)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &config,
        &mut layout,
        &runtimes,
        &pane_tracked_processes,
        &terminal_size,
    )?;

    let (mut event_writer, client_drain) = connect_client_event_drain(&config, &mut render_worker).await?;
    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::pty_event_channel();
    let mut sink_guards = Vec::new();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size,
    };

    let mut timers = ClientTimers::new(&config)?;
    let mut heartbeat_started_at = None;
    let mut render_dmg = ClientRenderDmg::Clean;

    let keep_attached = crate::request_router::handle_client_message(
        SessionClientMessage::Request(ClientRequest::OpenFile {
            pane_id: source_pane_id,
            path: path
                .to_str()
                .ok_or_else(|| rootcause::report!("Temporary test file path is not UTF-8"))?
                .to_owned(),
            line,
            column,
        }),
        &mut event_writer,
        &mut state,
        &mut timers,
        &mut heartbeat_started_at,
        &mut render_dmg,
    )
    .await?;

    test_that::assert_that!(keep_attached, eq(ClientSessionFlow::Continue));
    test_that::assert_that!(state.layout.active_pane_id()?, eq(new_pane_id));
    test_that::assert_that!(state.layout.active_tab()?.pane_ids().len(), eq(2));

    let expected_command = format!("nvim{expected_location} -- {}", self::utf8_path(&path)?);
    wait_for_runtime_snapshot_contains(&runtimes, new_pane_id, expected_command.trim_end())?;
    abort_client_drain(client_drain).await;

    Ok(())
}

fn layout(config: &ServerConfig) -> rootcause::Result<SessionLayout> {
    let mut layout = SessionLayout::initial(&config.session, metadata("sh", 1))?;
    layout.split_active_pane(config.user_config.layout, metadata("sh", 2), PaneSplitAxis::Vertical)?;

    Ok(layout)
}

fn tracked_cat_runtime_fixture() -> rootcause::Result<TrackedCatRuntimeFixture> {
    let tempdir = tempfile::tempdir()?;
    let mut config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;

    Arc::make_mut(&mut config.user_config)
        .tracked_processes
        .processes
        .push(TrackedProcess {
            id: TrackedProcessId::Codex,
            label: "cx",
            matchers: vec![ProcessMatcher::ExactExecutable("cat")],
        });

    crate::session::files::prepare_session_dirs(&config.paths)?;
    let terminal_size = TerminalSize::new(80, 24)?;
    let layout = SessionLayout::initial(&config.session, metadata("sh", 1))?;
    let pane_id = layout.active_pane_id()?;

    let runtimes = PaneRuntimes::spawn_for_start_seed(
        &config,
        &SessionStartSeed {
            layout: layout.clone(),
            // Wait for cat below so echo is disabled before any fixture input is sent. Otherwise the PTY echo
            // can satisfy a snapshot wait before cat's duplicate output scrolls that status out of view.
            startup_cmds: vec![(
                pane_id,
                ShellCmd::with_args("/bin/sh", ["-c", "stty -echo && exec /bin/cat"])?,
            )],
        },
        &terminal_size,
        Arc::new(tokio::sync::Notify::new()),
    )?;

    crate::screen_render::resize_panes_to_layout(&layout, &runtimes, &terminal_size)?;
    wait_for_runtime_fg_cmd(&runtimes, pane_id, "cat")?;

    Ok(TrackedCatRuntimeFixture {
        _tempdir: tempdir,
        config,
        terminal_size,
        layout,
        pane_id,
        runtimes,
    })
}

fn utf8_path(path: &std::path::Path) -> rootcause::Result<&str> {
    path.to_str()
        .ok_or_else(|| rootcause::report!("Test path is not UTF-8"))
}

fn metadata(cmd_label: &str, started_at: u64) -> SessionMetadata {
    SessionMetadata {
        cmd_label: cmd_label.to_owned(),
        cwd: "/tmp".to_owned(),
        started_at,
    }
}

async fn connect_client_event_drain(
    config: &ServerConfig,
    render_worker: &mut RenderWorker,
) -> rootcause::Result<(crate::render_worker::RenderWorkerSender, tokio::task::JoinHandle<()>)> {
    let listener = ServerListener::bind(&config.paths.socket)?;

    let (client_connection, server_connection) =
        tokio::try_join!(ClientConnection::connect(&config.paths.socket), listener.accept())?;

    let (mut client_reader, _client_writer) = client_connection.split();
    let client_drain = tokio::spawn(async move { while let Ok(Some(_event)) = client_reader.recv_event().await {} });
    let (_request_reader, event_writer) = server_connection.split();

    Ok((
        render_worker.attach_writer(event_writer, config.client_write_timeout)?,
        client_drain,
    ))
}

async fn abort_client_drain(handle: tokio::task::JoinHandle<()>) {
    handle.abort();
    let _ = tokio::time::timeout(Duration::from_secs(1), handle).await;
}

fn wait_for_pane_exit(runtimes: &PaneRuntimes, pane_id: PaneId) -> rootcause::Result<()> {
    let started_at = Instant::now();

    while runtimes.handle(pane_id)?.exit_state() == crate::pty::PtyExitState::Running {
        if started_at.elapsed() > Duration::from_secs(2) {
            return Err(
                rootcause::report!("Timed out waiting for muxr test pane exit").attach(format!("pane_id={pane_id}"))
            );
        }

        thread::sleep(Duration::from_millis(10));
    }

    Ok(())
}

fn wait_for_runtime_fg_cmd(runtimes: &PaneRuntimes, pane_id: PaneId, expected: &str) -> rootcause::Result<()> {
    let started_at = Instant::now();

    loop {
        let handle = runtimes.handle(pane_id)?;
        let output_generation = handle.output_generation();
        let snapshot = PaneCmdSnapshot::try_from(&handle)?;

        if let PaneCmdObservation::FgCmd(fg_cmd) = PaneCmdObservation::from(snapshot)
            && fg_cmd.leader_cmd().is_some_and(|cmd| cmd.executable == expected)
        {
            return Ok(());
        }

        let remaining = TEST_RUNTIME_READY_TIMEOUT.saturating_sub(started_at.elapsed());

        if remaining.is_zero() {
            return Err(
                rootcause::report!("Timed out waiting for muxr runtime fg cmd").attach(format!("expected={expected}"))
            );
        }

        handle.wait_for_output(output_generation, remaining);
    }
}

fn wait_for_runtime_snapshot_contains(runtimes: &PaneRuntimes, pane_id: PaneId, needle: &str) -> rootcause::Result<()> {
    let started_at = Instant::now();

    loop {
        let handle = runtimes.handle(pane_id)?;
        let output_generation = handle.output_generation();
        let snapshot = handle.pane_render_snapshot(crate::terminal::TerminalSnapshotScope::Full)?;

        if snapshot_text(snapshot.terminal()).contains(needle) {
            return Ok(());
        }

        let remaining = TEST_RUNTIME_READY_TIMEOUT.saturating_sub(started_at.elapsed());

        if remaining.is_zero() {
            return Err(
                rootcause::report!("Timed out waiting for muxr runtime snapshot").attach(format!("needle={needle}"))
            );
        }

        handle.wait_for_output(output_generation, remaining);
    }
}

fn snapshot_text(snapshot: &TerminalSnapshot) -> String {
    snapshot
        .rows()
        .iter()
        .flat_map(muxr_core::RenderRowSpan::cells)
        .map(muxr_core::RenderCell::text)
        .collect()
}

fn spawn_resized_runtimes(
    config: &ServerConfig,
    layout: &SessionLayout,
    terminal_size: &TerminalSize,
) -> rootcause::Result<PaneRuntimes> {
    let runtimes = PaneRuntimes::spawn_for_start_seed(
        config,
        &SessionStartSeed {
            layout: layout.clone(),
            startup_cmds: Vec::new(),
        },
        terminal_size,
        Arc::new(tokio::sync::Notify::new()),
    )?;

    crate::screen_render::resize_panes_to_layout(layout, &runtimes, terminal_size)?;

    Ok(runtimes)
}

fn seed_fallback_attention(
    config: &ServerConfig,
    layout: &SessionLayout,
    pane_tracked_processes: &PaneTrackedProcesses,
    active_pane_id: PaneId,
    fallback_pane_id: PaneId,
) -> rootcause::Result<()> {
    pane_tracked_processes.observe_test_status(
        &config.user_config,
        fallback_pane_id,
        &fg_tracked_process("claude"),
        b"\x1b]7501;state=blocked\x07",
    )?;

    assert_that!(
        pane_tracked_processes.attention_pane_ids(layout),
        eq(vec![fallback_pane_id])
    );

    pane_tracked_processes.observe_pane_cmd(
        config.user_config.as_ref(),
        active_pane_id,
        &fg_tracked_process("claude"),
    );

    Ok(())
}

fn fg_tracked_process(executable: &str) -> PaneCmdObservation {
    PaneCmdObservation::FgCmd(crate::pane::cmd::FgCmd::from_test_cmd(PaneProcess {
        name: Some(executable.to_owned()),
        path: None,
        pid: 42,
    }))
}

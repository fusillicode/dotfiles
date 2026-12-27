use crate::client::session::tests::*;
#[tokio::test(start_paused = true)]
async fn test_handle_cmd_handoff_sample_when_output_sample_is_pending_keeps_only_cwd_followup() -> rootcause::Result<()>
{
    let mut fixture = crate::client::session::tests::tracked_process::tracked_cat_runtime_fixture()?;
    let mut timers = ClientTimers::new(&fixture.config)?;
    timers.schedule_output_activity_samples(&[fixture.pane_id])?;
    timers.schedule_cmd_handoff_sample(fixture.pane_id)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &fixture.config,
        &mut fixture.layout,
        &fixture.runtimes,
        &pane_tracked_processes,
        &fixture.terminal_size,
    )?;

    let (mut event_writer, client_drain) =
        crate::client::session::tests::tracked_process::connect_client_event_drain(&fixture.config, &mut render_worker)
            .await?;

    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::tracked_process::pty_event_channel();
    let mut sink_guards = Vec::new();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &fixture.config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut fixture.layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut fixture.runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size: fixture.terminal_size,
    };

    let mut render_dmg = ClientRenderDmg::Clean;

    let flow =
        crate::screen_render::handle_cmd_handoff_sample(&mut timers, &mut event_writer, &mut state, &mut render_dmg)
            .await?;

    test_that::assert_that!(flow, eq(ClientSessionFlow::Continue));

    tokio::time::advance(Duration::from_millis(500)).await;

    let samples = timers.take_due_samples()?;

    test_that::assert_that!(
        samples,
        eq(crate::client::timers::PaneSamples {
            activity: vec![],
            cwd: vec![fixture.pane_id]
        })
    );

    crate::client::session::tests::tracked_process::abort_client_drain(client_drain).await;

    Ok(())
}

#[tokio::test(start_paused = true)]
async fn test_handle_output_activity_sample_when_runtime_process_is_tracked_stays_neutral() -> rootcause::Result<()> {
    let mut fixture = crate::client::session::tests::tracked_process::tracked_cat_runtime_fixture()?;
    fixture.write_screen_text("Working (1s • esc to interrupt)")?;
    let mut timers = ClientTimers::new(&fixture.config)?;
    timers.schedule_output_activity_samples(&[fixture.pane_id])?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &fixture.config,
        &mut fixture.layout,
        &fixture.runtimes,
        &pane_tracked_processes,
        &fixture.terminal_size,
    )?;

    let (mut event_writer, client_drain) =
        crate::client::session::tests::tracked_process::connect_client_event_drain(&fixture.config, &mut render_worker)
            .await?;

    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, _pty_event_receiver) = crate::client::session::tests::tracked_process::pty_event_channel();
    let mut sink_guards = Vec::new();

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &fixture.config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut fixture.layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut fixture.runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size: fixture.terminal_size,
    };

    let mut render_dmg = ClientRenderDmg::Clean;

    tokio::time::advance(Duration::from_millis(500)).await;

    let flow = crate::screen_render::handle_output_activity_sample(
        &mut timers,
        &mut event_writer,
        &mut state,
        &mut render_dmg,
    )
    .await?;

    test_that::assert_that!(flow, eq(ClientSessionFlow::Continue));
    test_that::assert_that!(
        state
            .pane_tracked_processes
            .snapshot(state.layout)
            .tracked_process_state(fixture.pane_id),
        eq(TrackedProcessState::Seen)
    );

    abort_client_drain(client_drain).await;

    Ok(())
}

#[test]
fn test_pty_observer_when_matched_process_reports_status_updates_attached_snapshot() -> rootcause::Result<()> {
    let fixture = tracked_cat_runtime_fixture()?;
    let tracker = PaneTrackedProcesses::default();
    let (sender, receiver) = kanal::bounded(1);
    let handle = fixture.runtimes.handle(fixture.pane_id)?;
    let observer = tracker.observer(Arc::clone(&fixture.config.user_config), fixture.pane_id, &handle);
    let _guard = handle.attach_observer(sender, Arc::default(), observer);
    let _viewport = handle.write_input(b"\x1b]7501;state=working:app=codex\x07\n")?;
    let start = Instant::now();

    loop {
        let remaining = Duration::from_secs(3)
            .checked_sub(start.elapsed())
            .ok_or_else(|| rootcause::report!("Missing status wakeup"))?;

        let _event = receiver.recv_timeout(remaining)?;
        fixture.runtimes.acknowledge_output_wakeups();

        if handle.take_status_dirty() {
            break;
        }
    }

    assert_that!(
        tracker.snapshot(&fixture.layout).tracked_process_state(fixture.pane_id),
        eq(TrackedProcessState::Busy)
    );

    Ok(())
}

#[test]
fn test_pty_observer_when_discovery_splits_first_report_preserves_busy() -> rootcause::Result<()> {
    let fixture = tracked_cat_runtime_fixture()?;
    let tracker = PaneTrackedProcesses::default();
    let (sender, _receiver) = kanal::bounded(1);
    let handle = fixture.runtimes.handle(fixture.pane_id)?;
    let observer = tracker.observer(Arc::clone(&fixture.config.user_config), fixture.pane_id, &handle);
    let _guard = handle.attach_observer(sender, Arc::default(), observer);

    handle.inject_output(b"\x1b]7501;state=")?;
    tracker.observe_runtime_pane_cmds(&fixture.config.user_config, &fixture.runtimes, &[fixture.pane_id])?;
    handle.inject_output(b"working:app=codex\x07")?;

    assert_that!(handle.take_status_dirty(), eq(true));
    assert_that!(
        tracker.snapshot(&fixture.layout).tracked_process_state(fixture.pane_id),
        eq(TrackedProcessState::Busy)
    );

    Ok(())
}

#[rstest::rstest]
#[case::agent("cx", TrackedProcessState::Busy)]
#[case::ordinary("cat", TrackedProcessState::None)]
#[tokio::test(start_paused = true)]
async fn test_handle_pane_output_when_exit_fills_channel_delivers_foreground_update(
    #[case] label: &str,
    #[case] expected: TrackedProcessState,
) -> rootcause::Result<()> {
    let mut fixture = tracked_cat_runtime_fixture()?;

    if expected == TrackedProcessState::None {
        Arc::make_mut(&mut fixture.config.user_config)
            .tracked_processes
            .processes
            .clear();
    }

    let mut timers = ClientTimers::new(&fixture.config)?;
    let pane_tracked_processes = PaneTrackedProcesses::default();

    let (layout_snapshot, mut render_worker) = crate::screen_render::initial_client_render(
        &fixture.config,
        &mut fixture.layout,
        &fixture.runtimes,
        &pane_tracked_processes,
        &fixture.terminal_size,
    )?;

    let (mut event_writer, client_drain) =
        crate::client::session::tests::tracked_process::connect_client_event_drain(&fixture.config, &mut render_worker)
            .await?;

    let delete_sessions = DeleteSessions::default();
    let (pty_event_sender, receiver) = kanal::bounded(1);
    pty_event_sender.send(PtyEvent::Exited)?;

    let mut sink_guards = vec![attach_pane_sink(
        &fixture.runtimes,
        &pty_event_sender,
        fixture.pane_id,
        &Arc::default(),
        &fixture.config,
        &pane_tracked_processes,
    )?];

    let mut state = ClientSessionState {
        pane_tracked_processes,
        config: &fixture.config,
        delete_sessions: &delete_sessions,
        input_mode: ServerInputMode::Normal,
        last_layout_snapshot: layout_snapshot,
        layout: &mut fixture.layout,
        pane_fullscreen: PaneFullscreen::default(),
        pty_event_sender: &pty_event_sender,
        render_worker: &mut render_worker,
        runtimes: &mut fixture.runtimes,
        scrollback_editor: None,
        sink_guards: &mut sink_guards,
        terminal_size: fixture.terminal_size,
    };

    let mut render_dmg = ClientRenderDmg::Clean;

    let handle = state.runtimes.handle(fixture.pane_id)?;
    handle.inject_output(b"\x1b]7501;state=working:app=codex\x07")?;

    assert_that!(state.runtimes.take_screen_dirty_panes(), eq(Vec::new()));

    for (queued, event) in [
        (PtyEvent::Exited, SessionPaneOutputMessage::PaneExited),
        (PtyEvent::OutputReady, SessionPaneOutputMessage::PaneOutputReady),
    ] {
        assert_that!(receiver.try_recv()?, eq(Some(queued)));

        let flow = crate::pty_output::handle_pane_output_message(
            Some(event),
            &mut event_writer,
            &mut state,
            &mut timers,
            &mut render_dmg,
        )
        .await?;

        assert_that!(flow, eq(ClientSessionFlow::Continue));
    }

    let status = state
        .last_layout_snapshot
        .tabs()
        .iter()
        .flat_map(muxr_core::TabSnapshot::panes)
        .find(|pane| pane.id == fixture.pane_id)
        .map(|pane| (pane.cmd_label.as_deref(), pane.tracked_process_state));

    assert_that!(status, eq(Some((Some(label), expected))));

    if expected == TrackedProcessState::None {
        assert_that!(render_dmg.is_clean(), eq(true));
    }

    abort_client_drain(client_drain).await;

    Ok(())
}

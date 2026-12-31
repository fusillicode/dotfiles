use muxr_core::TrackedProcessState::Busy;
use muxr_core::TrackedProcessState::Seen;
use muxr_core::TrackedProcessState::Unseen;
use test_that::prelude::*;

use crate::pane::cmd::PaneCmdUnknownReason;
use crate::pane::cmd::PaneProcess;
use crate::pane::tracked_process::*;

#[rstest::rstest]
#[case::codex("codex", "codex")]
#[case::claude("claude", "claude")]
#[case::claude_code("claude", "claude-code")]
#[case::opencode("opencode", "opencode")]
fn test_native_reports_when_background_agent_changes_phase_tracks_unread_results(
    #[case] name: &str,
    #[case] app: &str,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command(name, 42);

    for (phase, expected) in [
        ("idle", Seen),
        ("working", Busy),
        ("blocked", Unseen),
        ("working", Busy),
        ("done", Unseen),
        ("idle", Unseen),
        ("clear", Seen),
        ("error", Unseen),
    ] {
        tracker.observe_test_status(
            &config,
            pane,
            &cmd,
            format!("\x1b]7501;state={phase}:app={app}\x1b\\").as_bytes(),
        )?;

        assert_that!(state(&tracker, pane), eq(Some(expected)));
    }

    tracker.observe_test_status(
        &config,
        pane,
        &cmd,
        b"\x1b]133;A\x07\x1b]7501;state=working:app=other\x07",
    )?;

    assert_that!(state(&tracker, pane), eq(Some(Unseen)));

    tracker.observe_test_status(&config, pane, &cmd, b"\x1bc")?;

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    Ok(())
}

#[rstest::rstest]
#[case::before(true)]
#[case::after(false)]
fn test_completion_when_focus_precedes_or_follows_report_stays_acknowledged(
    #[case] focus_first: bool,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command("codex", 42);
    tracker.observe_test_status(&config, pane, &cmd, b"\x1b]7501;state=working\x07")?;

    if focus_first {
        tracker.acknowledge_attention(pane);
    }

    tracker.observe_test_status(&config, pane, &cmd, b"\x1b]7501;state=done\x07")?;

    if !focus_first {
        tracker.acknowledge_attention(pane);
    }

    tracker.acknowledge_attention(PaneId::new(2)?);

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    Ok(())
}

#[rstest::rstest]
#[case::start("A")]
#[case::new_prompt("N")]
fn test_prompt_when_fragmented_with_reports_respects_stream_order(#[case] marker: &str) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();

    let mut term =
        crate::terminal::TerminalState::with_scrollback(&muxr_core::TerminalSize::new(80, 24)?, config.scrollback);

    let work = "\x1b]7501;state=working:app=codex\x1b\\";
    let prompt = format!("\x1b]133;{marker}\x07");

    for (frames, expected) in [(format!("{work}{prompt}"), Seen), (format!("{prompt}{work}"), Busy)] {
        for byte in frames.bytes() {
            let _result = term.process(&[byte]);
            let signals = term.take_agent_signals();

            if !signals.is_empty() {
                tracker.refresh(&config, pane, || command("codex", 42), signals);
            }
        }

        assert_that!(state(&tracker, pane), eq(Some(expected)));
    }

    Ok(())
}

#[rstest::rstest]
#[case::cursor(
    "cursor",
    "chat - ⏳ Working .·· (main)",
    "chat - ❓ Waiting for you",
    "chat - 📝 Reviewing changes",
    "chat - ✅ Ready"
)]
#[case::gemini(
    "gemini",
    "✦  reading a file   ",
    "✋  Action Required (repo)   ",
    "◇  Ready (repo)",
    "◇  Ready"
)]
#[case::cursor_nested_context(
    "cursor",
    "chat (draft) - ⏳ Working (project (copy) - main)",
    "chat (draft) - 🔐 Waiting for confirmation (project (copy) - main)",
    "chat (draft) - ✅ Ready (project (copy) - main)",
    "chat (draft) - ✅ Ready"
)]
#[case::gemini_nested_context(
    "gemini",
    "✦  reading a file (project (copy))",
    "✋  Action Required (project (copy))   ",
    "◇  Ready (project (copy))   ",
    "◇  Ready"
)]
fn test_status_title_when_agent_finishes_requests_attention_only_once(
    #[case] name: &str,
    #[case] work: &str,
    #[case] block: &str,
    #[case] end: &str,
    #[case] ready: &str,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command(name, 42);
    tracker.observe_test_status(&config, pane, &cmd, b"Working ...\x1b]7501;state=working\x07")?;

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    let title =
        |label: &str| tracker.observe_test_status(&config, pane, &cmd, format!("\x1b]0;{label}\x07").as_bytes());

    for (label, expected) in [
        (ready, Seen),
        (work, Busy),
        ("static", Busy),
        (block, Unseen),
        (work, Busy),
        (end, Unseen),
        (ready, Unseen),
    ] {
        title(label)?;

        assert_that!(state(&tracker, pane), eq(Some(expected)));
    }

    tracker.acknowledge_attention(pane);
    tracker.acknowledge_attention(PaneId::new(2)?);
    title(ready)?;

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    Ok(())
}

#[rstest::rstest]
#[case::cursor("cursor", "chat\u{200e} - ⏳ Working", Busy)]
#[case::gemini("gemini", "✋  Action Required (repo\tname)", Unseen)]
fn test_status_title_when_unsafe_for_display_updates_activity_and_keeps_safe_title(
    #[case] name: &str,
    #[case] title: &str,
    #[case] expected: TrackedProcessState,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    let tracker = PaneTrackedProcesses::default();
    let agent = command(name, 42);
    tracker.observe_test_status(&config, pane, &agent, b"\x1b]0;First\x07")?;

    tracker.observe_test_status(&config, pane, &agent, format!("\x1b]0;{title}\x07").as_bytes())?;
    let fields = tracker.snapshot(&layout);

    assert_that!(fields.tracked_process_state(pane), eq(expected));
    assert_that!(fields.title(pane), eq("First"));

    Ok(())
}

#[rstest::rstest]
#[case::same_agent(command("codex", 42), ForegroundChange::Activity, Some(Busy))]
#[case::other_group(command("codex", 43), ForegroundChange::Unchanged, Some(Seen))]
#[case::other_agent(command("claude", 42), ForegroundChange::Unchanged, Some(Seen))]
#[case::shell(PaneCmdObservation::Shell, ForegroundChange::Unchanged, None)]
#[case::ordinary(command("sleep", 43), ForegroundChange::Unchanged, None)]
#[case::failed_lookup(missing_group(), ForegroundChange::Activity, Some(Busy))]
fn test_refresh_when_discovery_races_first_report_applies_only_matching_status(
    #[case] newer: PaneCmdObservation,
    #[case] expected_change: ForegroundChange,
    #[case] expected_state: Option<TrackedProcessState>,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();

    let mut term =
        crate::terminal::TerminalState::with_scrollback(&muxr_core::TerminalSize::new(80, 24)?, config.scrollback);

    let _outcome = term.process(b"\x1b]7501;state=working\x07");

    let change = tracker.refresh(
        &config,
        pane,
        || {
            // The handoff timer publishes while the PTY reader is sampling the foreground.
            tracker.observe_pane_cmd(&config, pane, &newer);

            command("codex", 42)
        },
        term.take_agent_signals(),
    );

    assert_that!(change, eq(expected_change));
    assert_that!(state(&tracker, pane), eq(expected_state));

    Ok(())
}

#[rstest::rstest]
#[case::shell(PaneCmdObservation::Shell, None)]
#[case::ordinary(command("sleep", 43), Some(("sleep", TrackedProcessState::None)))]
#[case::replacement(command("claude", 43), Some(("cl", Seen)))]
#[case::failed_lookup(missing_group(), Some(("cx", Seen)))]
fn test_finish_sample_when_agent_discovery_finishes_first_applies_newer_verified_observation(
    #[case] newer: PaneCmdObservation,
    #[case] expected: Option<(&str, TrackedProcessState)>,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let mut attachment = Attachment::default();
    let first_sample = attachment.begin_sample(pane);
    let next_sample = attachment.begin_sample(pane);
    let first = TrackedProcessCmdObservation::from_pane_cmd(&config, &command("codex", 42));
    let next = TrackedProcessCmdObservation::from_pane_cmd(&config, &newer);

    attachment.finish_sample(first_sample, first, Vec::new());
    attachment.finish_sample(next_sample, next, Vec::new());

    let entry = attachment
        .by_pane
        .get(&pane)
        .and_then(PaneSlot::snapshot)
        .map(|(label, state, _)| (label, state));

    assert_that!(entry, eq(expected));

    Ok(())
}

#[test]
fn test_refresh_when_agent_leaves_and_returns_discards_old_report() -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command("cursor", 42);
    tracker.observe_pane_cmd(&config, pane, &cmd);

    let change = tracker.refresh(
        &config,
        pane,
        || {
            tracker.observe_pane_cmd(&config, pane, &PaneCmdObservation::Shell);
            tracker.observe_pane_cmd(&config, pane, &cmd);

            cmd.clone()
        },
        vec![AgentSignal::Title("chat - ⏳ Working".to_owned())],
    );

    assert_that!(change, eq(ForegroundChange::Unchanged));
    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    Ok(())
}

#[test]
fn test_observation_when_replaced_drops_stale_sample_and_preserves_continuous_identity() -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command("codex", 42);
    tracker.observe_test_status(&config, pane, &cmd, b"\x1b]7501;state=working\x07")?;
    tracker.observe_pane_cmd(&config, pane, &cmd);

    tracker.observe_test_status(&config, pane, &missing_group(), b"\x1b]7501;state=done\x07")?;

    assert_that!(state(&tracker, pane), eq(Some(Busy)));

    tracker.refresh(
        &config,
        pane,
        || {
            tracker.observe_pane_cmd(&config, pane, &command("codex", 43));

            cmd.clone()
        },
        vec![],
    );

    let current_group = tracker
        .inner
        .lock()
        .by_pane
        .get(&pane)
        .and_then(|slot| slot.process.as_ref())
        .map(|p| p.identity.group);

    assert_that!(current_group, eq(Some(43)));
    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    tracker.observe_test_status(&config, pane, &command("codex", 43), b"\x1b]7501;state=working\x07")?;
    tracker.observe_pane_cmd(&config, pane, &command("claude", 43));

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    tracker.observe_pane_cmd(&config, pane, &PaneCmdObservation::Shell);

    assert_that!(state(&tracker, pane), eq(None));

    Ok(())
}

#[test]
fn test_focus_when_siblings_have_masked_alerts_acknowledges_only_focused_pane() -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let other = PaneId::new(2)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command("codex", 42);
    tracker.acknowledge_attention(other);

    for id in [pane, other] {
        tracker.observe_test_status(
            &config,
            id,
            &cmd,
            b"\x1b]7501;state=blocked\x07\x1b]7501;state=blocked:id=a\x07",
        )?;
    }

    assert_that!(state(&tracker, pane), eq(Some(Unseen)));
    assert_that!(state(&tracker, other), eq(Some(Seen)));

    tracker.acknowledge_attention(pane);
    tracker.observe_test_status(&config, other, &cmd, b"\x1b]7501;state=blocked:id=a/b\x07")?;
    tracker.acknowledge_attention(PaneId::new(3)?);

    tracker.observe_test_status(
        &config,
        pane,
        &cmd,
        b"\x1b]7501;state=blocked:id=a\x07\x1b]7501;state=clear:id=a\x07",
    )?;

    assert_that!(state(&tracker, pane), eq(Some(Seen)));
    assert_that!(state(&tracker, other), eq(Some(Unseen)));

    Ok(())
}

#[rstest::rstest]
#[case::working("working", Busy)]
#[case::blocked("blocked", Unseen)]
#[case::done("done", Unseen)]
fn test_status_when_ui_is_delayed_projects_last_root_after_child_burst(
    #[case] phase: &str,
    #[case] expected: TrackedProcessState,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let burst = "\x1b]7501;state=blocked:id=a/b\x07\x1b]7501;state=clear:id=a\x07".repeat(1000);
    let frames = format!("\x1b]7501;state={phase}\x07{burst}");
    tracker.observe_test_status(&config, pane, &command("claude", 42), frames.as_bytes())?;

    assert_that!(state(&tracker, pane), eq(Some(expected)));

    Ok(())
}

#[test]
fn test_child_blocks_when_full_ignores_new_ids_until_capacity_returns() -> rootcause::Result<()> {
    use std::fmt::Write as _;
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command("codex", 42);
    let mut frames = String::from("\x1b]7501;state=working\x07");

    for i in 0..65 {
        write!(frames, "\x1b]7501;state=blocked:id=c{i}\x07")?;
    }

    tracker.observe_test_status(&config, pane, &cmd, frames.as_bytes())?;
    frames.clear();

    for i in 0..64 {
        write!(frames, "\x1b]7501;state=done:id=c{i}\x07")?;
    }

    tracker.observe_test_status(&config, pane, &cmd, frames.as_bytes())?;

    assert_that!(state(&tracker, pane), eq(Some(Busy)));

    tracker.observe_test_status(&config, pane, &cmd, b"\x1b]7501;state=blocked:id=c64\x07")?;

    assert_that!(state(&tracker, pane), eq(Some(Unseen)));

    tracker.observe_test_status(
        &config,
        pane,
        &command("opencode", 43),
        b"\x1b]7501;state=blocked:id=a\x07",
    )?;

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    Ok(())
}

#[test]
fn test_pane_when_reused_or_untracked_drops_old_status() -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;
    let pane = PaneId::new(1)?;
    let tracker = PaneTrackedProcesses::default();
    let cmd = command("codex", 42);
    tracker.observe_test_status(&config, pane, &cmd, b"\x1b]7501;state=blocked\x07")?;
    tracker.remove_pane(pane);
    tracker.observe_pane_cmd(&config, pane, &cmd);

    assert_that!(state(&tracker, pane), eq(Some(Seen)));

    tracker.observe_test_status(&config, pane, &command("vim", 43), b"\x1b]7501;state=working\x07")?;

    assert_that!(state(&tracker, pane), eq(None));

    Ok(())
}

#[rstest::rstest]
#[case::leader(Some("cargo"), Ok(vec![(43, Some("rustc"))]), Some(("cargo", TrackedProcessState::None)))]
#[case::wrapped_agent(Some("agg"), Ok(vec![(43, Some("codex"))]), Some(("cx", Seen)))]
#[case::padded_agent(Some("agg"), Ok(vec![(43, Some("codex "))]), Some(("cx", Seen)))]
#[case::recovered_leader(None, Ok(vec![(42, Some("cat"))]), Some(("cat", TrackedProcessState::None)))]
#[case::survivor(None, Ok(vec![(43, Some("cat"))]), Some(("cat", TrackedProcessState::None)))]
#[case::ambiguous(None, Ok(vec![(43, Some("cat")), (44, Some("cat"))]), None)]
#[case::partial(None, Ok(vec![(43, Some("cat")), (44, None)]), None)]
#[case::unreadable(None, Ok(vec![(43, None)]), None)]
#[case::empty(None, Ok(vec![]), None)]
#[case::failed(None, Err(ProcessGroupLookupError::Failed), None)]
fn test_foreground_when_group_is_sampled_projects_only_verified_labels(
    #[case] leader: Option<&str>,
    #[case] members: Result<Vec<(u32, Option<&str>)>, ProcessGroupLookupError>,
    #[case] expected: Option<(&str, TrackedProcessState)>,
) -> rootcause::Result<()> {
    let tracker = PaneTrackedProcesses::default();
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    tracker.observe_pane_cmd(&config, pane, &command("old", 9));

    let leader = leader.map(|name| PaneProcess {
        name: Some(name.to_owned()),
        path: None,
        pid: 42,
    });

    let members = members.map(|processes| {
        processes
            .into_iter()
            .map(|(pid, name)| PaneProcess {
                pid,
                name: name.map(str::to_owned),
                path: None,
            })
            .collect()
    });

    let foreground = PaneCmdObservation::FgCmd(FgCmd::from_test_group(42, leader, members));

    tracker.observe_pane_cmd(&config, pane, &foreground);
    let snapshot = tracker.snapshot(&layout);

    assert_that!(
        snapshot
            .cmd_label(pane)
            .map(|label| (label, snapshot.tracked_process_state(pane))),
        eq(expected)
    );
    assert_that!(tracker.attention_pane_ids(&layout), eq(Vec::new()));

    Ok(())
}

#[rstest::rstest]
#[case::shell(PaneCmdObservation::Shell, false)]
#[case::failed_lookup(missing_group(), false)]
#[case::reuse(PaneCmdObservation::Shell, true)]
fn test_refresh_when_newer_sample_clears_label_discards_late_label(
    #[case] newer: PaneCmdObservation,
    #[case] reuse: bool,
) -> rootcause::Result<()> {
    let tracker = PaneTrackedProcesses::default();
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    let initial = tracker.observe_pane_cmd(&config, pane, &command("sleep", 42));

    let late = tracker.refresh(
        &config,
        pane,
        || {
            if reuse {
                tracker.remove_pane(pane);
            }

            tracker.observe_pane_cmd(&config, pane, &newer);

            command("sleep", 42)
        },
        Vec::new(),
    );

    assert_that!(initial, eq(ForegroundChange::LabelOnly));
    assert_that!(late, eq(ForegroundChange::Unchanged));
    assert_that!(tracker.snapshot(&layout), eq(PaneSnapshotFields::default()));

    Ok(())
}

#[rstest::rstest]
#[case::icon_and_title("0")]
#[case::window_title("2")]
fn test_harness_title_when_agent_reports_path_only_changes_live_title(#[case] osc: &str) -> rootcause::Result<()> {
    let tracker = PaneTrackedProcesses::default();
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    let agent = command("codex", 42);
    tracker.observe_pane_cmd(&config, pane, &agent);

    let mut expected = layout
        .snapshot_with_runtime_metadata(&tracker.snapshot(&layout))?
        .tabs()[0]
        .panes()[0]
        .clone();

    expected.title = "/".to_owned();

    tracker.observe_test_status(&config, pane, &agent, format!("\x1b]{osc};/\x07").as_bytes())?;
    let snapshot = layout.snapshot_with_runtime_metadata(&tracker.snapshot(&layout))?;

    assert_that!(snapshot.tabs()[0].panes()[0], eq(expected));

    Ok(())
}
#[rstest::rstest]
#[case::empty(b"\x1b]0;\x07", command("codex", 42), "")]
#[case::reset(b"\x1bc", command("codex", 42), "")]
#[case::shell(b"\x1b]0;zsh\x07", PaneCmdObservation::Shell, "")]
#[case::replacement(b"", command("claude", 43), "")]
#[case::new_group(b"", command("codex", 43), "")]
#[case::unverified(b"\x1b]0;unverified\x07", missing_group(), "First")]
#[case::update(b"\x1b]2;Second\x1b\\", command("codex", 42), "Second")]
fn test_harness_title_when_foreground_changes_tracks_current_owner(
    #[case] bytes: &[u8],
    #[case] next: PaneCmdObservation,
    #[case] expected: &str,
) -> rootcause::Result<()> {
    let tracker = PaneTrackedProcesses::default();
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    let agent = command("codex", 42);
    tracker.observe_test_status(&config, pane, &agent, b"\x1b]0;First\x07")?;

    tracker.observe_test_status(&config, pane, &next, bytes)?;
    let snapshot = layout.snapshot_with_runtime_metadata(&tracker.snapshot(&layout))?;

    assert_that!(snapshot.tabs()[0].panes()[0].title, eq(expected));

    Ok(())
}

#[test]
fn test_harness_title_when_only_window_title_changes_redraws_sidebar_once() -> rootcause::Result<()> {
    let tracker = PaneTrackedProcesses::default();
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    let agent = command("cursor", 42);
    tracker.observe_pane_cmd(&config, pane, &agent);

    let send = || {
        tracker.refresh(
            &config,
            pane,
            || agent.clone(),
            vec![AgentSignal::WindowTitle("chat - ⏳ Working".to_owned())],
        )
    };

    let first = send();
    let repeated = send();
    let fields = tracker.snapshot(&layout);

    assert_that!(first, eq(ForegroundChange::LabelOnly));
    assert_that!(repeated, eq(ForegroundChange::Unchanged));
    assert_that!(fields.title(pane), eq("chat - ⏳ Working"));
    assert_that!(fields.tracked_process_state(pane), eq(Seen));

    Ok(())
}

#[test]
fn test_harness_title_when_agent_resumes_or_reattaches_requires_new_report() -> rootcause::Result<()> {
    let tracker = PaneTrackedProcesses::default();
    let config = MuxrConfig::new()?;
    let layout = crate::state::test_helpers::layout("work")?;
    let pane = layout.active_pane_id()?;
    let agent = command("claude", 42);
    let report = b"\x1b]2;First\x07";
    tracker.observe_test_status(&config, pane, &agent, report)?;

    tracker.observe_pane_cmd(&config, pane, &PaneCmdObservation::Shell);
    tracker.observe_pane_cmd(&config, pane, &agent);
    let resumed = tracker.snapshot(&layout);
    tracker.observe_test_status(&config, pane, &agent, report)?;
    let attached = PaneTrackedProcesses::default();
    attached.observe_pane_cmd(&config, pane, &agent);
    let initial = attached.snapshot(&layout);
    attached.observe_test_status(&config, pane, &agent, report)?;

    assert_that!(resumed.title(pane), eq(""));
    assert_that!(initial, eq(resumed));
    assert_that!(attached.snapshot(&layout), eq(tracker.snapshot(&layout)));
    assert_that!(attached.snapshot(&layout).title(pane), eq("First"));

    Ok(())
}

#[rstest::rstest]
#[case::codex(command("codex", 42), Some(TrackedProcessId::Codex))]
#[case::native(command("codex-aarch64-apple-darwin", 42), Some(TrackedProcessId::Codex))]
#[case::claude(command("claude", 42), Some(TrackedProcessId::Claude))]
#[case::cursor(command("cursor-agent", 42), Some(TrackedProcessId::Cursor))]
#[case::shell(PaneCmdObservation::Shell, None)]
#[case::unknown(PaneCmdObservation::Unknown { reason: PaneCmdUnknownReason::MissingFgProcessGroup }, None)]
fn test_tracked_process_id_when_sampling_uses_only_current_observation(
    #[case] observation: PaneCmdObservation,
    #[case] expected: Option<TrackedProcessId>,
) -> rootcause::Result<()> {
    let config = MuxrConfig::new()?;

    let id = observation.tracked_process_id(&config);

    test_that::assert_that!(id, eq(expected));

    Ok(())
}

fn missing_group() -> PaneCmdObservation {
    PaneCmdObservation::Unknown {
        reason: PaneCmdUnknownReason::MissingFgProcessGroup,
    }
}

fn command(executable: &str, pid: u32) -> PaneCmdObservation {
    PaneCmdObservation::FgCmd(FgCmd::from_test_cmd(PaneProcess {
        name: Some(executable.to_owned()),
        path: None,
        pid,
    }))
}

fn state(tracker: &PaneTrackedProcesses, pane: PaneId) -> Option<TrackedProcessState> {
    tracker
        .inner
        .lock()
        .by_pane
        .get(&pane)
        .and_then(|slot| slot.process.as_ref())
        .map(|p| p.lifecycle.state())
}

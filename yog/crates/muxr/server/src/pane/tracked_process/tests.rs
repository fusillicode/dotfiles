use muxr_core::TrackedProcessState::Busy;
use muxr_core::TrackedProcessState::Seen;
use muxr_core::TrackedProcessState::Unseen;
use test_that::prelude::*;

use crate::pane::cmd::PaneCmd;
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
#[case::same_agent("codex", 42, TrackedProcessStateChange::Changed, Busy)]
#[case::other_group("codex", 43, TrackedProcessStateChange::Unchanged, Seen)]
#[case::other_agent("claude", 42, TrackedProcessStateChange::Unchanged, Seen)]
fn test_refresh_when_discovery_races_first_report_applies_only_matching_status(
    #[case] agent: &str,
    #[case] group: u32,
    #[case] expected_change: TrackedProcessStateChange,
    #[case] expected_state: TrackedProcessState,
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
            tracker.observe_pane_cmd(&config, pane, &command(agent, group));

            command("codex", 42)
        },
        term.take_agent_signals(),
    );

    assert_that!(change, eq(expected_change));
    assert_that!(state(&tracker, pane), eq(Some(expected_state)));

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

    assert_that!(change, eq(TrackedProcessStateChange::Unchanged));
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

    tracker.observe_test_status(
        &config,
        pane,
        &PaneCmdObservation::Unknown {
            reason: crate::pane::cmd::PaneCmdUnknownReason::MissingFgProcessGroup,
        },
        b"\x1b]7501;state=done\x07",
    )?;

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

fn command(executable: &str, pid: u32) -> PaneCmdObservation {
    PaneCmdObservation::FgCmd(FgCmd::from_test_cmd(PaneCmd {
        executable: executable.to_owned(),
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

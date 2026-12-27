use std::mem;
use std::pin::Pin;
use std::time::Duration;

use bbtree::unsync::BBTreeMap;
use bbtree::unsync::BBTreeSet;
use bbtree::unsync::bbtree_map::Entry;
use muxr_core::PaneId;
use rootcause::report;
use tokio::time;
use tokio::time::Instant;
use tokio::time::Interval;
use tokio::time::Sleep;

use crate::render_state::ClientRenderDmg;
use crate::server::ServerConfig;

const CMD_HANDOFF_SAMPLE_DELAY: Duration = Duration::from_millis(50);
const OUTPUT_ACTIVITY_SAMPLE_DELAY: Duration = Duration::from_millis(500);
const INTERACTIVE_RENDER_BOOST_FOR: Duration = Duration::from_millis(250);
const INTERACTIVE_RENDER_FRAME_INTERVAL: Duration = Duration::from_millis(10);
const RENDER_FRAME_INTERVAL: Duration = Duration::from_millis(16);
const SLEEP_DISABLED_FOR: Duration = Duration::from_hours(24);

#[cfg_attr(test, derive(Debug, Eq, PartialEq))]
pub struct PaneSamples {
    pub activity: Vec<PaneId>,
    pub cwd: Vec<PaneId>,
}

pub struct ClientTimers {
    pub cmd_handoff_sample: Pin<Box<Sleep>>,
    cmd_handoff_sample_panes: BBTreeSet<PaneId>,
    cwd_sample_panes: BBTreeMap<PaneId, Instant>,
    pub(crate) output_activity_sample: Pin<Box<Sleep>>,
    output_activity_sample_panes: BBTreeMap<PaneId, Instant>,
    interactive_render_until: Option<Instant>,
    last_render_at: Option<Instant>,
    render_deadline: Option<Instant>,
    pub render_sleep: Pin<Box<Sleep>>,
    pub heartbeat: Interval,
}

impl ClientTimers {
    pub fn new(config: &ServerConfig) -> rootcause::Result<Self> {
        let heartbeat_start = Instant::now()
            .checked_add(config.client_heartbeat_interval)
            .ok_or_else(|| report!("Heartbeat interval overflowed"))?;

        Ok(Self {
            cmd_handoff_sample: Box::pin(time::sleep_until(disabled_sleep_deadline()?)),
            cmd_handoff_sample_panes: BBTreeSet::new(),
            cwd_sample_panes: BBTreeMap::new(),
            output_activity_sample: Box::pin(time::sleep_until(disabled_sleep_deadline()?)),
            output_activity_sample_panes: BBTreeMap::new(),
            interactive_render_until: None,
            last_render_at: None,
            render_deadline: None,
            render_sleep: Box::pin(time::sleep_until(disabled_sleep_deadline()?)),
            heartbeat: time::interval_at(heartbeat_start, config.client_heartbeat_interval),
        })
    }

    pub fn schedule_cmd_handoff_sample(&mut self, pane_id: PaneId) -> rootcause::Result<()> {
        let now = Instant::now();

        let deadline = now
            .checked_add(CMD_HANDOFF_SAMPLE_DELAY)
            .ok_or_else(|| report!("Command handoff sample deadline overflowed"))?;

        self.cmd_handoff_sample.as_mut().reset(deadline);
        self.cmd_handoff_sample_panes.insert(pane_id);

        // A compound command can change directory after the handoff without producing more output.
        let cwd_deadline = now
            .checked_add(OUTPUT_ACTIVITY_SAMPLE_DELAY)
            .ok_or_else(|| report!("Shell cwd sample deadline overflowed"))?;

        self.cwd_sample_panes.insert(pane_id, cwd_deadline);

        self.sync_output_activity_sample_sleep()
    }

    pub fn remove_cmd_handoff_sample_pane(&mut self, pane_id: PaneId) -> rootcause::Result<()> {
        self.cmd_handoff_sample_panes.remove(&pane_id);

        if self.cwd_sample_panes.remove(&pane_id).is_some() {
            self.sync_output_activity_sample_sleep()?;
        }

        if self.cmd_handoff_sample_panes.is_empty() {
            self.cmd_handoff_sample.as_mut().reset(disabled_sleep_deadline()?);
        }

        Ok(())
    }

    pub fn take_cmd_handoff_sample_panes(&mut self) -> rootcause::Result<Vec<PaneId>> {
        // Consume the whole set and reset it in one move; repeated removals would add tree operations.
        let pane_ids = mem::take(&mut self.cmd_handoff_sample_panes).into_iter().collect();
        // `tokio::time::Sleep` stays ready after it fires. Disable the one-shot immediately after consuming it so
        // the attached-client select loop cannot hot-spin and starve PTY rendering after a prompt submit.
        self.cmd_handoff_sample.as_mut().reset(disabled_sleep_deadline()?);

        Ok(pane_ids)
    }

    pub fn sync_render_deadline(&mut self, render_dmg: &ClientRenderDmg) -> rootcause::Result<()> {
        if render_dmg.is_clean() {
            if self.render_deadline.is_some() {
                self.disable_render_sleep()?;
            }

            return Ok(());
        }

        let Some(current_deadline) = self.render_deadline else {
            return self.schedule_render_frame();
        };

        let next_deadline = self.next_render_deadline(Instant::now())?;

        if next_deadline < current_deadline {
            self.set_render_deadline(next_deadline);
        }

        Ok(())
    }

    pub fn record_interactive_input(&mut self) -> rootcause::Result<()> {
        let now = Instant::now();

        let interactive_render_until = now
            .checked_add(INTERACTIVE_RENDER_BOOST_FOR)
            .ok_or_else(|| report!("Interactive render boost deadline overflowed"))?;

        self.interactive_render_until = Some(interactive_render_until);

        if let Some(current_deadline) = self.render_deadline {
            let next_deadline = self.next_render_deadline(now)?;

            if next_deadline < current_deadline {
                self.set_render_deadline(next_deadline);
            }
        }

        Ok(())
    }

    pub fn complete_render_frame(&mut self) -> rootcause::Result<()> {
        // First dirty frame after idle renders immediately; completed frames move the next deadline forward so
        // continuous output remains capped by the normal frame interval.
        self.last_render_at = Some(Instant::now());

        self.disable_render_sleep()
    }

    pub fn disable_render_sleep(&mut self) -> rootcause::Result<()> {
        self.render_deadline = None;
        self.render_sleep.as_mut().reset(disabled_sleep_deadline()?);

        Ok(())
    }

    pub(crate) fn schedule_output_activity_samples(&mut self, pane_ids: &[PaneId]) -> rootcause::Result<()> {
        let deadline = Instant::now()
            .checked_add(OUTPUT_ACTIVITY_SAMPLE_DELAY)
            .ok_or_else(|| report!("Output activity sample deadline overflowed"))?;

        let mut added = false;

        for pane_id in pane_ids {
            if let Entry::Vacant(entry) = self.output_activity_sample_panes.entry(*pane_id) {
                entry.insert(deadline);
                added = true;
            }
        }

        if added {
            self.sync_output_activity_sample_sleep()?;
        }

        Ok(())
    }

    pub(crate) fn remove_output_activity_sample_pane(&mut self, pane_id: PaneId) -> rootcause::Result<()> {
        self.remove_output_activity_sample_panes(&[pane_id])
    }

    pub(crate) fn remove_output_activity_sample_panes(&mut self, pane_ids: &[PaneId]) -> rootcause::Result<()> {
        let mut removed = false;

        for pane_id in pane_ids {
            removed |= self.output_activity_sample_panes.remove(pane_id).is_some();
        }

        if removed {
            self.sync_output_activity_sample_sleep()?;
        }

        Ok(())
    }

    pub(crate) fn take_due_samples(&mut self) -> rootcause::Result<PaneSamples> {
        let now = Instant::now();

        let samples = PaneSamples {
            activity: take_due(&mut self.output_activity_sample_panes, now),
            cwd: take_due(&mut self.cwd_sample_panes, now),
        };

        self.sync_output_activity_sample_sleep()?;

        Ok(samples)
    }

    // Regression context: scheduling every dirty frame at `now + RENDER_FRAME_INTERVAL` made key echo wait a full
    // extra frame after PTY output arrived. Keep the low-wakeup model by rendering the first dirty frame after idle
    // immediately, then rate-limit follow-up frames from the last render attempt. The 10ms cap is limited to a short
    // post-input window so key echo can feel closer to Zellij without making bulk output render at 100fps forever.
    // Avoid a separate user-input deadline path; the adaptive cap keeps one scheduler and tags only recent PTY-bound
    // input as latency-sensitive.
    fn schedule_render_frame(&mut self) -> rootcause::Result<()> {
        let deadline = self.next_render_deadline(Instant::now())?;
        self.set_render_deadline(deadline);

        Ok(())
    }

    fn next_render_deadline(&self, now: Instant) -> rootcause::Result<Instant> {
        let Some(last_render_at) = self.last_render_at else {
            return Ok(now);
        };

        let frame_interval = self.render_frame_interval(now);

        let rate_limited_deadline = last_render_at
            .checked_add(frame_interval)
            .ok_or_else(|| report!("Render frame deadline overflowed"))?;

        Ok(if rate_limited_deadline > now {
            rate_limited_deadline
        } else {
            now
        })
    }

    fn render_frame_interval(&self, now: Instant) -> Duration {
        match self.interactive_render_until {
            Some(deadline) if deadline >= now => INTERACTIVE_RENDER_FRAME_INTERVAL,
            _ => RENDER_FRAME_INTERVAL,
        }
    }

    fn set_render_deadline(&mut self, deadline: Instant) {
        self.render_deadline = Some(deadline);
        self.render_sleep.as_mut().reset(deadline);
    }

    fn sync_output_activity_sample_sleep(&mut self) -> rootcause::Result<()> {
        let deadline = self
            .output_activity_sample_panes
            .values()
            .chain(self.cwd_sample_panes.values())
            .copied()
            .min();

        self.output_activity_sample
            .as_mut()
            .reset(deadline.map_or_else(crate::client::timers::disabled_sleep_deadline, Ok)?);

        Ok(())
    }
}

fn take_due(deadlines: &mut BBTreeMap<PaneId, Instant>, now: Instant) -> Vec<PaneId> {
    let panes = deadlines
        .iter()
        .filter_map(|(id, deadline)| (*deadline <= now).then_some(*id))
        .collect();

    for id in &panes {
        let _removed = deadlines.remove(id);
    }

    panes
}

fn disabled_sleep_deadline() -> rootcause::Result<Instant> {
    Instant::now()
        .checked_add(SLEEP_DISABLED_FOR)
        .ok_or_else(|| report!("Disabled timer deadline overflowed"))
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[tokio::test]
    async fn test_client_timers_when_cmd_handoff_sample_is_taken_disables_sleep() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let pane_id = PaneId::new(1)?;
        let mut timers = ClientTimers::new(&config)?;

        timers.schedule_cmd_handoff_sample(pane_id)?;
        let scheduled_deadline = timers.cmd_handoff_sample.deadline();

        assert_that!(timers.take_cmd_handoff_sample_panes()?, eq(vec![pane_id]));

        assert_that!(timers.cmd_handoff_sample_panes, is_empty());
        assert_that!(timers.cmd_handoff_sample.deadline(), gt(scheduled_deadline));

        Ok(())
    }

    #[tokio::test]
    async fn test_client_timers_when_multiple_cmd_handoffs_are_pending_returns_all_panes() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let pane_1 = PaneId::new(1)?;
        let pane_2 = PaneId::new(2)?;
        let mut timers = ClientTimers::new(&config)?;

        timers.schedule_cmd_handoff_sample(pane_2)?;
        timers.schedule_cmd_handoff_sample(pane_1)?;

        assert_that!(timers.take_cmd_handoff_sample_panes()?, eq(vec![pane_1, pane_2]));
        assert_that!(timers.cmd_handoff_sample_panes, is_empty());

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_pending_cmd_handoff_pane_is_removed_drops_sample() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let pane_1 = PaneId::new(1)?;
        let pane_2 = PaneId::new(2)?;
        let mut timers = ClientTimers::new(&config)?;

        timers.schedule_cmd_handoff_sample(pane_1)?;
        timers.schedule_cmd_handoff_sample(pane_2)?;
        timers.remove_cmd_handoff_sample_pane(pane_1)?;

        let handoff = timers.take_cmd_handoff_sample_panes()?;
        tokio::time::advance(OUTPUT_ACTIVITY_SAMPLE_DELAY).await;
        let delayed = timers.take_due_samples()?;

        assert_that!(handoff, eq(vec![pane_2]));
        assert_that!(
            delayed,
            eq(PaneSamples {
                activity: vec![],
                cwd: vec![pane_2]
            })
        );
        assert_that!(timers.output_activity_sample.deadline(), gt(Instant::now()));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_output_stays_dirty_preserves_first_sample_deadline() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let pane_id = PaneId::new(1)?;
        let mut timers = ClientTimers::new(&config)?;

        timers.schedule_output_activity_samples(&[pane_id])?;
        let deadline = timers.output_activity_sample.deadline();

        for _ in 0..1_000 {
            timers.schedule_output_activity_samples(&[pane_id])?;
        }

        assert_that!(timers.output_activity_sample.deadline(), eq(deadline));

        tokio::time::advance(OUTPUT_ACTIVITY_SAMPLE_DELAY).await;

        assert_that!(timers.take_due_samples()?.activity, eq(vec![pane_id]));
        assert_that!(timers.output_activity_sample.deadline(), gt(deadline));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_output_samples_have_distinct_deadlines_keeps_future_pane_pending()
    -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let pane_1 = PaneId::new(1)?;
        let pane_2 = PaneId::new(2)?;
        let mut timers = ClientTimers::new(&config)?;

        timers.schedule_output_activity_samples(&[pane_1])?;
        let first_deadline = timers.output_activity_sample.deadline();
        tokio::time::advance(Duration::from_millis(100)).await;
        timers.schedule_output_activity_samples(&[pane_2])?;

        assert_that!(timers.output_activity_sample.deadline(), eq(first_deadline));

        tokio::time::advance(Duration::from_millis(400)).await;

        assert_that!(timers.take_due_samples()?.activity, eq(vec![pane_1]));

        let second_deadline = timers.output_activity_sample.deadline();

        assert_that!(second_deadline, gt(first_deadline));

        tokio::time::advance(Duration::from_millis(100)).await;

        assert_that!(timers.take_due_samples()?.activity, eq(vec![pane_2]));
        assert_that!(timers.output_activity_sample.deadline(), gt(second_deadline));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_output_sample_is_removed_disables_its_sleep() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let pane_id = PaneId::new(1)?;
        let mut timers = ClientTimers::new(&config)?;

        timers.schedule_output_activity_samples(&[pane_id])?;
        let scheduled_deadline = timers.output_activity_sample.deadline();
        timers.remove_output_activity_sample_panes(&[pane_id])?;

        assert_that!(timers.output_activity_sample_panes, is_empty());
        assert_that!(timers.output_activity_sample.deadline(), gt(scheduled_deadline));

        Ok(())
    }

    #[tokio::test]
    async fn test_client_timers_when_render_is_clean_keeps_render_sleep_disabled() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;

        let threshold = tokio::time::Instant::now()
            .checked_add(Duration::from_hours(23))
            .ok_or_else(|| report!("Test threshold overflowed"))?;

        timers.sync_render_deadline(&ClientRenderDmg::Clean)?;

        assert_that!(timers.render_deadline, eq(None));
        assert_that!(timers.render_sleep.deadline(), gt(threshold));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_render_becomes_dirty_after_idle_schedules_immediate_frame() -> rootcause::Result<()>
    {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;
        let disabled_deadline = timers.render_sleep.deadline();

        let earliest_deadline = tokio::time::Instant::now();
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        let latest_deadline = tokio::time::Instant::now();

        let scheduled_deadline = timers.render_sleep.deadline();

        assert_that!(timers.render_deadline, eq(Some(scheduled_deadline)));
        assert_that!(scheduled_deadline, ge(earliest_deadline));
        assert_that!(scheduled_deadline, le(latest_deadline));
        assert_that!(scheduled_deadline, lt(disabled_deadline));

        Ok(())
    }

    #[tokio::test]
    async fn test_client_timers_when_render_stays_dirty_keeps_existing_deadline() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;

        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        let scheduled_deadline = timers.render_sleep.deadline();
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;

        assert_that!(timers.render_sleep.deadline(), eq(scheduled_deadline));
        assert_that!(timers.render_deadline, eq(Some(scheduled_deadline)));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_render_recently_flushed_rate_limits_next_dirty_frame() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;

        timers.sync_render_deadline(&ClientRenderDmg::Full)?;

        let earliest_deadline = tokio::time::Instant::now()
            .checked_add(RENDER_FRAME_INTERVAL)
            .ok_or_else(|| report!("Test render deadline overflowed"))?;

        timers.complete_render_frame()?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;

        let latest_deadline = tokio::time::Instant::now()
            .checked_add(RENDER_FRAME_INTERVAL)
            .ok_or_else(|| report!("Test render deadline overflowed"))?;

        let scheduled_deadline = timers.render_sleep.deadline();

        assert_that!(timers.render_deadline, eq(Some(scheduled_deadline)));
        assert_that!(scheduled_deadline, ge(earliest_deadline));
        assert_that!(scheduled_deadline, le(latest_deadline));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_interactive_input_recently_arrived_uses_interactive_frame_interval()
    -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;

        timers.sync_render_deadline(&ClientRenderDmg::Full)?;

        let earliest_deadline = tokio::time::Instant::now()
            .checked_add(INTERACTIVE_RENDER_FRAME_INTERVAL)
            .ok_or_else(|| report!("Test interactive render deadline overflowed"))?;

        timers.complete_render_frame()?;
        timers.record_interactive_input()?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;

        let latest_deadline = tokio::time::Instant::now()
            .checked_add(INTERACTIVE_RENDER_FRAME_INTERVAL)
            .ok_or_else(|| report!("Test interactive render deadline overflowed"))?;

        let scheduled_deadline = timers.render_sleep.deadline();

        assert_that!(timers.render_deadline, eq(Some(scheduled_deadline)));
        assert_that!(scheduled_deadline, ge(earliest_deadline));
        assert_that!(scheduled_deadline, le(latest_deadline));

        Ok(())
    }

    #[tokio::test]
    async fn test_client_timers_when_interactive_input_is_expired_uses_bulk_frame_interval() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;
        let now = tokio::time::Instant::now();
        timers.last_render_at = Some(now);

        timers.interactive_render_until = Some(
            now.checked_sub(Duration::from_millis(1))
                .ok_or_else(|| report!("Test interactive render deadline underflowed"))?,
        );

        let expected_deadline = now
            .checked_add(RENDER_FRAME_INTERVAL)
            .ok_or_else(|| report!("Test render deadline overflowed"))?;

        assert_that!(timers.next_render_deadline(now)?, eq(expected_deadline));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn test_client_timers_when_interactive_input_arrives_shortens_pending_bulk_deadline() -> rootcause::Result<()>
    {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;
        timers.last_render_at = Some(tokio::time::Instant::now());

        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        let bulk_deadline = timers.render_sleep.deadline();
        timers.record_interactive_input()?;
        timers.sync_render_deadline(&ClientRenderDmg::Full)?;

        let interactive_deadline = timers.render_sleep.deadline();

        assert_that!(timers.render_deadline, eq(Some(interactive_deadline)));
        assert_that!(interactive_deadline, lt(bulk_deadline));

        Ok(())
    }

    #[tokio::test]
    async fn test_client_timers_when_render_flushes_disables_render_sleep() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let config = crate::server::test_helpers::server_config(tempdir.path(), "work")?;
        let mut timers = ClientTimers::new(&config)?;

        timers.sync_render_deadline(&ClientRenderDmg::Full)?;
        let scheduled_deadline = timers.render_sleep.deadline();
        timers.complete_render_frame()?;

        assert_that!(timers.render_deadline, eq(None));
        assert_that!(timers.render_sleep.deadline(), gt(scheduled_deadline));

        Ok(())
    }
}

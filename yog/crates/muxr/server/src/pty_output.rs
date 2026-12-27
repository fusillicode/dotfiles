use crate::client::session;
use crate::client::session::ClientSessionState;
use crate::client::session::ReapedPanes;
use crate::client::timers::ClientTimers;
use crate::render_state::ClientRenderDmg;
use crate::render_state::ClientSessionFlow;
use crate::session::runtime::SessionPaneOutputMessage;

pub async fn handle_pane_output_message(
    event: Option<SessionPaneOutputMessage>,
    event_writer: &mut impl crate::event_writer::ServerEventSink,
    state: &mut ClientSessionState<'_>,
    timers: &mut ClientTimers,
    render_dmg: &mut ClientRenderDmg,
) -> rootcause::Result<ClientSessionFlow> {
    match event {
        Some(SessionPaneOutputMessage::PaneExited) => {
            // An exit can be the event that occupied the bounded bridge while the final output wakeup was rejected.
            // Its delivery has now freed capacity. It can also be consumed before an older OutputReady marker, so
            // clear the session-wide gate before re-publishing sticky screen, label and status changes; otherwise
            // surviving panes may remain dirty behind the exited pane's marker.
            state.runtimes.acknowledge_output_wakeups();
            state.runtimes.retry_output_wakeups()?;

            match session::handle_reaped_panes(state, event_writer, timers).await? {
                ReapedPanes::Unchanged | ReapedPanes::LayoutChanged => {}
                ReapedPanes::Stop => return Ok(ClientSessionFlow::Disconnect),
            }

            Ok(ClientSessionFlow::Continue)
        }
        Some(SessionPaneOutputMessage::PaneOutputReady) => {
            // Clear wakeup gates before taking sticky damage. Output racing this boundary is included in this sweep
            // or publishes the next wakeup, so screen, label and status changes reach the client.
            state.runtimes.acknowledge_output_wakeups();
            let screen_dirty_panes = state.runtimes.take_screen_dirty_panes();
            let screen_dirty = !screen_dirty_panes.is_empty();

            let screen_dirty_visible = crate::screen_render::pane_ids_visible_render_dmg(
                state.layout,
                &state.pane_fullscreen,
                &state.terminal_size,
                &screen_dirty_panes,
            )?;

            // PTY output from hidden panes can still update foreground metadata, but it must not make the
            // attached client rebuild the visible frame when the effective pane layout cannot show those cells.
            render_dmg.include_dmg(screen_dirty_visible.clone());
            // Start the coalescing window before bounded writer sends below; otherwise slow sends add another frame.
            timers.sync_render_deadline(render_dmg)?;
            let (status_panes, labels_changed) = state.runtimes.take_foreground_changes();

            if screen_dirty {
                timers.schedule_output_activity_samples(&screen_dirty_panes)?;
            }

            if labels_changed || !status_panes.is_empty() {
                let dirty = crate::screen_render::pane_ids_visible_render_dmg(
                    state.layout,
                    &state.pane_fullscreen,
                    &state.terminal_size,
                    &status_panes,
                )?;

                if crate::screen_render::flush_tracked_process_runtime_layout(
                    timers,
                    event_writer,
                    state,
                    render_dmg,
                    dirty,
                )
                .await?
                    == ClientSessionFlow::Disconnect
                {
                    return Ok(ClientSessionFlow::Disconnect);
                }
            }

            // PTY exit status is sticky state. Detached exits wake the server loop through `pane_exit_notify`; while
            // attached, the bounded output channel is only a wakeup hint, so sweep the sticky state here.
            let reap = session::handle_reaped_panes(state, event_writer, timers).await?;

            if matches!(reap, ReapedPanes::Stop) {
                return Ok(ClientSessionFlow::Disconnect);
            }

            state.runtimes.retry_output_wakeups()?;

            Ok(ClientSessionFlow::Continue)
        }
        None => Ok(ClientSessionFlow::Disconnect),
    }
}

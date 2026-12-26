use muxr_core::ClientKey;
use muxr_core::PaneId;

use crate::client::session::ClientSessionState;
use crate::keyboard_input::CommandInput;
use crate::pty::PtyHandle;
use crate::pty::PtyViewportMove;
use crate::render_state::PaneInputRenderPriority;
use crate::render_state::PaneRenderSignal;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaneInputOutcome {
    pub cmd_handoff_pane_id: Option<PaneId>,
    pub render_priority: PaneInputRenderPriority,
    pub render_signal: PaneRenderSignal,
}

impl PaneInputOutcome {
    const fn ignored() -> Self {
        Self {
            cmd_handoff_pane_id: None,
            render_priority: PaneInputRenderPriority::Bulk,
            render_signal: PaneRenderSignal::Unchanged,
        }
    }
}

pub fn handle_client_input(bytes: &[u8], state: &ClientSessionState<'_>) -> rootcause::Result<PaneInputOutcome> {
    handle_active_pane_bytes(
        bytes,
        state,
        CommandInput::from(bytes),
        PaneInputRenderPriority::Interactive,
        PtyHandle::write_input,
    )
}

pub fn handle_client_paste(bytes: &[u8], state: &ClientSessionState<'_>) -> rootcause::Result<PaneInputOutcome> {
    // Bracketed paste can contain newlines as data; only raw input newlines mean prompt submission.
    handle_active_pane_bytes(
        bytes,
        state,
        CommandInput::MayEcho,
        PaneInputRenderPriority::Bulk,
        PtyHandle::write_paste,
    )
}

pub fn handle_client_key(key: &ClientKey, state: &ClientSessionState<'_>) -> rootcause::Result<PaneInputOutcome> {
    let (pane_id, handle) = active_pane_handle_with_id(state)?;
    let keyboard_protocol = handle.application_mode().keyboard_protocol;

    let Some(bytes) = crate::keyboard_input::pane_key_input_bytes(key, keyboard_protocol) else {
        return Ok(PaneInputOutcome::ignored());
    };

    if bytes.is_empty() {
        return Ok(PaneInputOutcome::ignored());
    }

    let interaction = CommandInput::from_key_input(key, &bytes);

    write_active_pane_user_input(
        pane_id,
        &handle,
        interaction,
        PaneInputRenderPriority::Interactive,
        |handle| handle.write_input(&bytes),
    )
}

fn handle_active_pane_bytes(
    bytes: &[u8],
    state: &ClientSessionState<'_>,
    interaction: CommandInput,
    render_priority: PaneInputRenderPriority,
    write: impl FnOnce(&PtyHandle, &[u8]) -> rootcause::Result<PtyViewportMove>,
) -> rootcause::Result<PaneInputOutcome> {
    if bytes.is_empty() {
        return Ok(PaneInputOutcome::ignored());
    }

    let (pane_id, handle) = active_pane_handle_with_id(state)?;

    write_active_pane_user_input(pane_id, &handle, interaction, render_priority, |handle| {
        write(handle, bytes)
    })
}

fn write_active_pane_user_input(
    pane_id: PaneId,
    handle: &PtyHandle,
    interaction: CommandInput,
    render_priority: PaneInputRenderPriority,
    write: impl FnOnce(&PtyHandle) -> rootcause::Result<PtyViewportMove>,
) -> rootcause::Result<PaneInputOutcome> {
    let viewport_move = write(handle)?;

    let cmd_handoff_pane_id = (interaction == CommandInput::Submit).then_some(pane_id);

    Ok(PaneInputOutcome {
        cmd_handoff_pane_id,
        render_priority,
        render_signal: PaneRenderSignal::from_dmg_and_deadline(
            if viewport_move == crate::pty::PtyViewportMove::MovedToBottom {
                crate::render_state::ClientRenderDmg::pane(pane_id)
            } else {
                crate::render_state::ClientRenderDmg::Clean
            },
            crate::render_state::PaneRenderDeadlineSync::Sync,
        ),
    })
}

fn active_pane_handle_with_id(state: &ClientSessionState<'_>) -> rootcause::Result<(PaneId, PtyHandle)> {
    let pane_id = state.layout.active_pane_id()?;
    let handle = state.runtimes.handle(pane_id)?;

    Ok((pane_id, handle))
}

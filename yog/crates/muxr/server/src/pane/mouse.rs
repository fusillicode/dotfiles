use muxr_core::ClientMouseEvent;
use muxr_core::ClientMouseEventPhase;
use muxr_core::ClientMousePosition;
use muxr_core::PaneRegionContainment;
use muxr_core::PaneRegionSnapshot;
use muxr_core::PaneScrollDirection;
use rootcause::report;

use crate::client::session::ClientSessionState;
use crate::pane::focus::PaneFocusClientOutcome;
use crate::pane::scroll;
use crate::pane::tracked_process::TrackedProcessClientChange;
use crate::pane::tracked_process::TrackedProcessUserInteraction;
use crate::pty::PtyMouseWrite;
use crate::render_state::PaneRenderSignal;
use crate::terminal::TerminalApplicationMode;
use crate::terminal::TerminalCursorKeyMode;
use crate::terminal::TerminalMouseEventReport;
use crate::terminal::TerminalMouseProtocol;
use crate::terminal::TerminalMouseProtocolEncoding;
use crate::terminal::TerminalScreenMode;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaneMouseClientOutcome {
    pub focus: PaneFocusClientOutcome,
    pub render_signal: PaneRenderSignal,
    pub tracked_process_change: Option<TrackedProcessClientChange>,
}

impl PaneMouseClientOutcome {
    const fn unchanged() -> Self {
        Self {
            focus: PaneFocusClientOutcome::Unchanged,
            render_signal: PaneRenderSignal::Unchanged,
            tracked_process_change: None,
        }
    }
}

pub fn handle_mouse_event_client_request(
    event: ClientMouseEvent,
    state: &mut ClientSessionState<'_>,
) -> rootcause::Result<PaneMouseClientOutcome> {
    let Some(region) = crate::screen_render::visible_pane_region_snapshot_at_position(state, event.position)? else {
        return Ok(PaneMouseClientOutcome::unchanged());
    };

    let handle = state.runtimes.handle(*region.id())?;
    let action = PaneMouseAction::from_event(event, handle.application_mode());

    match action {
        PaneMouseAction::ForwardToPty { focus, protocol } => {
            // Focus-reporting apps must observe the pane transition before the click bytes; only the layout render can
            // wait until after forwarding the mouse packet.
            let focus = if focus == PaneMouseFocus::FocusPointedPane {
                crate::pane::focus::handle_focus_pane_at_client_request(event.position, state)?
            } else {
                PaneFocusClientOutcome::Unchanged
            };

            let prepared_input = state.pane_tracked_processes.prepare_for_input(
                *region.id(),
                TrackedProcessUserInteraction::MayEcho,
                &handle,
            );

            let viewport_move = match handle.write_mouse_event(event, &region, protocol)? {
                PtyMouseWrite::Ignored => {
                    return Ok(PaneMouseClientOutcome {
                        focus,
                        render_signal: PaneRenderSignal::Unchanged,
                        tracked_process_change: None,
                    });
                }
                PtyMouseWrite::Sent(viewport_move) => viewport_move,
            };

            let tracked_process_change = state.pane_tracked_processes.record_client_user_interaction(
                state.layout,
                *region.id(),
                TrackedProcessUserInteraction::MayEcho,
                prepared_input,
            )?;

            Ok(PaneMouseClientOutcome {
                focus,
                render_signal: PaneRenderSignal::from_dmg_and_deadline(
                    if viewport_move == crate::pty::PtyViewportMove::MovedToBottom {
                        crate::render_state::ClientRenderDmg::pane(*region.id())
                    } else {
                        crate::render_state::ClientRenderDmg::Clean
                    },
                    crate::render_state::PaneRenderDeadlineSync::Sync,
                ),
                tracked_process_change,
            })
        }
        PaneMouseAction::FauxScrollPty {
            cursor_key_mode,
            direction,
        } => {
            let prepared_input = state.pane_tracked_processes.prepare_for_input(
                *region.id(),
                TrackedProcessUserInteraction::MayEcho,
                &handle,
            );

            let viewport_move = handle.write_faux_scroll_input(direction, cursor_key_mode)?;

            let tracked_process_change = state.pane_tracked_processes.record_client_user_interaction(
                state.layout,
                *region.id(),
                TrackedProcessUserInteraction::MayEcho,
                prepared_input,
            )?;

            Ok(PaneMouseClientOutcome {
                focus: PaneFocusClientOutcome::Unchanged,
                render_signal: PaneRenderSignal::from_dmg_and_deadline(
                    if viewport_move == crate::pty::PtyViewportMove::MovedToBottom {
                        crate::render_state::ClientRenderDmg::pane(*region.id())
                    } else {
                        crate::render_state::ClientRenderDmg::Clean
                    },
                    crate::render_state::PaneRenderDeadlineSync::Sync,
                ),
                tracked_process_change,
            })
        }
        PaneMouseAction::ScrollHistory { direction } => {
            let outcome = scroll::handle_scroll_pane_wheel_client_request(event.position, direction, state)?;

            Ok(PaneMouseClientOutcome {
                focus: PaneFocusClientOutcome::Unchanged,
                render_signal: outcome.render_signal,
                tracked_process_change: None,
            })
        }
        PaneMouseAction::FocusPane => Ok(PaneMouseClientOutcome {
            focus: crate::pane::focus::handle_focus_pane_at_client_request(event.position, state)?,
            render_signal: PaneRenderSignal::Unchanged,
            tracked_process_change: None,
        }),
        PaneMouseAction::NoAction => Ok(PaneMouseClientOutcome::unchanged()),
    }
}

pub fn encode_pty_mouse_event(
    event: ClientMouseEvent,
    region: &PaneRegionSnapshot,
    protocol: TerminalMouseProtocol,
) -> rootcause::Result<Option<Vec<u8>>> {
    if protocol.event_report(event) == TerminalMouseEventReport::Drop {
        return Ok(None);
    }

    let Some((row, col)) = pane_local_mouse_position(event.position, region) else {
        return Ok(None);
    };

    let row = row.checked_add(1).ok_or_else(|| report!("muxr mouse row overflowed"))?;

    let col = col
        .checked_add(1)
        .ok_or_else(|| report!("muxr mouse column overflowed"))?;

    match protocol.encoding {
        TerminalMouseProtocolEncoding::Sgr => Ok(Some(sgr_mouse_event_bytes(event, row, col))),
        TerminalMouseProtocolEncoding::Default => Ok(default_mouse_event_bytes(event, row, col)),
        TerminalMouseProtocolEncoding::Utf8 => Ok(utf8_mouse_event_bytes(event, row, col)),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PaneMouseAction {
    ForwardToPty {
        focus: PaneMouseFocus,
        // Keep the protocol chosen during action resolution so PTY output parsed before the write cannot reclassify or
        // drop the same mouse event.
        protocol: TerminalMouseProtocol,
    },
    FauxScrollPty {
        cursor_key_mode: TerminalCursorKeyMode,
        direction: PaneScrollDirection,
    },
    FocusPane,
    NoAction,
    ScrollHistory {
        direction: PaneScrollDirection,
    },
}

impl PaneMouseAction {
    fn from_event(event: ClientMouseEvent, mode: TerminalApplicationMode) -> Self {
        let focus = PaneMouseFocus::from(event);

        if let Some(direction) = wheel_direction(event) {
            if let Some(protocol) = mode.mouse_protocol
                && protocol.event_report(event) == TerminalMouseEventReport::Report
            {
                return Self::ForwardToPty {
                    focus: PaneMouseFocus::PreserveFocus,
                    protocol,
                };
            }

            if mode.screen_mode == TerminalScreenMode::Alternate {
                return Self::FauxScrollPty {
                    cursor_key_mode: mode.cursor_key_mode,
                    direction,
                };
            }

            return Self::ScrollHistory { direction };
        }

        if let Some(protocol) = mode.mouse_protocol
            && protocol.event_report(event) == TerminalMouseEventReport::Report
        {
            return Self::ForwardToPty { focus, protocol };
        }

        if focus == PaneMouseFocus::FocusPointedPane {
            return Self::FocusPane;
        }

        Self::NoAction
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PaneMouseFocus {
    FocusPointedPane,
    PreserveFocus,
}

impl From<ClientMouseEvent> for PaneMouseFocus {
    fn from(event: ClientMouseEvent) -> Self {
        if event.phase == ClientMouseEventPhase::Press && event.button & (32 | 64) == 0 && event.button & 0b11 != 0b11 {
            Self::FocusPointedPane
        } else {
            Self::PreserveFocus
        }
    }
}

const fn wheel_direction(event: ClientMouseEvent) -> Option<PaneScrollDirection> {
    if event.button & 64 == 0 {
        return None;
    }

    match event.button & 0b11 {
        0 => Some(PaneScrollDirection::Up),
        1 => Some(PaneScrollDirection::Down),
        _ => None,
    }
}

fn pane_local_mouse_position(position: ClientMousePosition, region: &PaneRegionSnapshot) -> Option<(u16, u16)> {
    if region.containment(position.row, position.col) == PaneRegionContainment::Outside {
        return None;
    }

    Some((
        position.row.checked_sub(region.row())?,
        position.col.checked_sub(region.col())?,
    ))
}

fn sgr_mouse_event_bytes(event: ClientMouseEvent, row: u16, col: u16) -> Vec<u8> {
    let final_byte = match event.phase {
        ClientMouseEventPhase::Press => "M",
        ClientMouseEventPhase::Release => "m",
    };

    format!("\x1b[<{};{col};{row}{final_byte}", event.button).into_bytes()
}

fn default_mouse_event_bytes(event: ClientMouseEvent, row: u16, col: u16) -> Option<Vec<u8>> {
    let button = if event.phase == ClientMouseEventPhase::Release {
        (event.button & !0b11) | 0b11
    } else {
        event.button
    };

    let button = u8::try_from(button.checked_add(32)?).ok()?;
    let col = u8::try_from(col.checked_add(32)?).ok()?;
    let row = u8::try_from(row.checked_add(32)?).ok()?;

    Some(vec![0x1b, b'[', b'M', button, col, row])
}

fn utf8_mouse_event_bytes(event: ClientMouseEvent, row: u16, col: u16) -> Option<Vec<u8>> {
    let button = if event.phase == ClientMouseEventPhase::Release {
        (event.button & !0b11) | 0b11
    } else {
        event.button
    };

    let mut bytes = b"\x1b[M".to_vec();
    push_utf8_mouse_value(&mut bytes, button.checked_add(32)?)?;
    push_utf8_mouse_value(&mut bytes, col.checked_add(32)?)?;
    push_utf8_mouse_value(&mut bytes, row.checked_add(32)?)?;

    Some(bytes)
}

fn push_utf8_mouse_value(bytes: &mut Vec<u8>, value: u16) -> Option<()> {
    let ch = char::from_u32(u32::from(value))?;
    let mut encoded = [0; 4];
    bytes.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());

    Some(())
}

#[cfg(test)]
mod tests {
    use muxr_core::ClientMousePosition;
    use muxr_core::PaneMouseMode;
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;
    use crate::terminal::TerminalMouseProtocol;
    use crate::terminal::TerminalMouseProtocolEncoding;
    use crate::terminal::TerminalMouseProtocolMode;

    #[test]
    fn test_encode_pty_mouse_event_when_sgr_mouse_is_enabled_translates_to_pane_local_position() -> rootcause::Result<()>
    {
        let event = ClientMouseEvent {
            button: 0,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { row: 4, col: 7 },
        };

        let region = PaneRegionSnapshot::new(muxr_core::PaneId::new(1)?, 5, 3, 10, 4, PaneMouseMode::ButtonMotion, 0)?;

        assert_that!(
            encode_pty_mouse_event(
                event,
                &region,
                TerminalMouseProtocol {
                    mode: TerminalMouseProtocolMode::PressRelease,
                    encoding: TerminalMouseProtocolEncoding::Sgr
                },
            )?,
            eq(Some(b"\x1b[<0;3;2M".to_vec()))
        );

        Ok(())
    }

    #[test]
    fn test_encode_pty_mouse_event_when_protocol_ignores_motion_returns_none() -> rootcause::Result<()> {
        let event = ClientMouseEvent {
            button: 32,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { row: 4, col: 7 },
        };

        let region = PaneRegionSnapshot::new(muxr_core::PaneId::new(1)?, 5, 3, 10, 4, PaneMouseMode::ButtonMotion, 0)?;

        assert_that!(
            encode_pty_mouse_event(
                event,
                &region,
                TerminalMouseProtocol {
                    mode: TerminalMouseProtocolMode::Press,
                    encoding: TerminalMouseProtocolEncoding::Sgr
                },
            )?,
            eq(None)
        );

        Ok(())
    }

    #[test]
    fn test_encode_pty_mouse_event_when_button_motion_gets_no_button_motion_returns_none() -> rootcause::Result<()> {
        let event = ClientMouseEvent {
            button: 35,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { row: 4, col: 7 },
        };

        let region = PaneRegionSnapshot::new(muxr_core::PaneId::new(1)?, 5, 3, 10, 4, PaneMouseMode::ButtonMotion, 0)?;

        assert_that!(
            encode_pty_mouse_event(
                event,
                &region,
                TerminalMouseProtocol {
                    mode: TerminalMouseProtocolMode::ButtonMotion,
                    encoding: TerminalMouseProtocolEncoding::Sgr
                },
            )?,
            eq(None)
        );

        Ok(())
    }

    #[test]
    fn test_encode_pty_mouse_event_when_any_motion_gets_no_button_motion_reports_event() -> rootcause::Result<()> {
        let event = ClientMouseEvent {
            button: 35,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { row: 4, col: 7 },
        };

        let region = PaneRegionSnapshot::new(muxr_core::PaneId::new(1)?, 5, 3, 10, 4, PaneMouseMode::AnyMotion, 0)?;

        assert_that!(
            encode_pty_mouse_event(
                event,
                &region,
                TerminalMouseProtocol {
                    mode: TerminalMouseProtocolMode::AnyMotion,
                    encoding: TerminalMouseProtocolEncoding::Sgr
                },
            )?,
            eq(Some(b"\x1b[<35;3;2M".to_vec()))
        );

        Ok(())
    }

    #[test]
    fn test_encode_pty_mouse_event_when_utf8_mouse_is_enabled_writes_utf8_values() -> rootcause::Result<()> {
        let event = ClientMouseEvent {
            button: 0,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { row: 4, col: 7 },
        };

        let region = PaneRegionSnapshot::new(muxr_core::PaneId::new(1)?, 5, 3, 10, 4, PaneMouseMode::ButtonMotion, 0)?;

        assert_that!(
            encode_pty_mouse_event(
                event,
                &region,
                TerminalMouseProtocol {
                    mode: TerminalMouseProtocolMode::PressRelease,
                    encoding: TerminalMouseProtocolEncoding::Utf8
                },
            )?,
            eq(Some(b"\x1b[M #\"".to_vec()))
        );

        Ok(())
    }

    #[rstest]
    #[case::wheel_up(64)]
    #[case::wheel_down(65)]
    fn test_resolve_pane_mouse_action_when_wheel_is_reported_forwards_to_pty(#[case] button: u16) {
        let event = mouse_press(button);

        let protocol = TerminalMouseProtocol {
            encoding: TerminalMouseProtocolEncoding::Sgr,
            mode: TerminalMouseProtocolMode::Press,
        };

        let mode = application_mode(
            TerminalScreenMode::Normal,
            TerminalCursorKeyMode::Normal,
            Some(protocol),
        );

        assert_that!(
            PaneMouseAction::from_event(event, mode),
            eq(PaneMouseAction::ForwardToPty {
                focus: PaneMouseFocus::PreserveFocus,
                protocol,
            })
        );
    }

    #[rstest]
    #[case::wheel_up(64, PaneScrollDirection::Up)]
    #[case::wheel_down(65, PaneScrollDirection::Down)]
    fn test_resolve_pane_mouse_action_when_alternate_screen_without_mouse_protocol_faux_scrolls_pty(
        #[case] button: u16,
        #[case] direction: PaneScrollDirection,
    ) {
        let event = mouse_press(button);

        assert_that!(
            PaneMouseAction::from_event(
                event,
                self::application_mode(TerminalScreenMode::Alternate, TerminalCursorKeyMode::Application, None),
            ),
            eq(PaneMouseAction::FauxScrollPty {
                cursor_key_mode: TerminalCursorKeyMode::Application,
                direction,
            })
        );
    }

    #[rstest]
    #[case::wheel_up(64, PaneScrollDirection::Up)]
    #[case::wheel_down(65, PaneScrollDirection::Down)]
    fn test_resolve_pane_mouse_action_when_plain_pane_receives_wheel_scrolls_history(
        #[case] button: u16,
        #[case] direction: PaneScrollDirection,
    ) {
        let event = mouse_press(button);

        assert_that!(
            PaneMouseAction::from_event(
                event,
                self::application_mode(TerminalScreenMode::Normal, TerminalCursorKeyMode::Normal, None),
            ),
            eq(PaneMouseAction::ScrollHistory { direction })
        );
    }

    #[test]
    fn test_resolve_pane_mouse_action_when_click_is_reported_forwards_to_pty_and_focuses() {
        let event = mouse_press(0);

        let protocol = TerminalMouseProtocol {
            encoding: TerminalMouseProtocolEncoding::Sgr,
            mode: TerminalMouseProtocolMode::Press,
        };

        let mode = application_mode(
            TerminalScreenMode::Normal,
            TerminalCursorKeyMode::Normal,
            Some(protocol),
        );

        assert_that!(
            PaneMouseAction::from_event(event, mode),
            eq(PaneMouseAction::ForwardToPty {
                focus: PaneMouseFocus::FocusPointedPane,
                protocol,
            })
        );
    }

    #[test]
    fn test_resolve_pane_mouse_action_when_click_is_not_reported_focuses_pane() {
        let event = mouse_press(0);

        assert_that!(
            PaneMouseAction::from_event(
                event,
                self::application_mode(TerminalScreenMode::Normal, TerminalCursorKeyMode::Normal, None),
            ),
            eq(PaneMouseAction::FocusPane)
        );
    }

    #[test]
    fn test_resolve_pane_mouse_action_when_motion_is_not_reported_has_no_action() {
        let event = mouse_press(32);

        assert_that!(
            PaneMouseAction::from_event(
                event,
                self::application_mode(TerminalScreenMode::Normal, TerminalCursorKeyMode::Normal, None),
            ),
            eq(PaneMouseAction::NoAction)
        );
    }

    #[test]
    fn test_resolve_pane_mouse_action_when_button_motion_is_reported_forwards_motion() {
        let event = mouse_press(32);

        let protocol = TerminalMouseProtocol {
            encoding: TerminalMouseProtocolEncoding::Sgr,
            mode: TerminalMouseProtocolMode::ButtonMotion,
        };

        let mode = application_mode(
            TerminalScreenMode::Normal,
            TerminalCursorKeyMode::Normal,
            Some(protocol),
        );

        assert_that!(
            PaneMouseAction::from_event(event, mode),
            eq(PaneMouseAction::ForwardToPty {
                focus: PaneMouseFocus::PreserveFocus,
                protocol,
            })
        );
    }

    fn application_mode(
        screen_mode: TerminalScreenMode,
        cursor_key_mode: TerminalCursorKeyMode,
        mouse_protocol: Option<TerminalMouseProtocol>,
    ) -> TerminalApplicationMode {
        TerminalApplicationMode {
            screen_mode,
            cursor_key_mode,
            keyboard_protocol: crate::terminal::TerminalKeyboardProtocol::Legacy,
            focus_reporting: crate::terminal::TerminalFocusReporting::Disabled,
            mouse_protocol,
        }
    }

    const fn mouse_press(button: u16) -> ClientMouseEvent {
        ClientMouseEvent {
            button,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { row: 1, col: 2 },
        }
    }
}

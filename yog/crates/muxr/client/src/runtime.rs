use std::io;
use std::io::Read;
use std::mem;
use std::path::Path;
use std::slice;
use std::sync::mpsc::SyncSender;
use std::thread;
use std::time::Duration;

use muxr_config::KeybindingMode;
use muxr_config::KeybindingsConfig;
use muxr_config::LocalKeybindingAction;
use muxr_config::MuxrConfig;
use muxr_core::ClientKey;
use muxr_core::ClientKeyCode;
use muxr_core::ClientKeyModifiers;
use muxr_core::ClientMouseEvent;
use muxr_core::ClientRequest;
use muxr_core::RenderUpdate;
use muxr_core::ServerEvent;
use muxr_core::SessionName;
use muxr_core::TerminalSize;
use muxr_transport::ClientRequestWriter;
use rootcause::prelude::ResultExt;
use rootcause::report;
use thread::JoinHandle;
use time::Interval;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;
use tokio::sync::watch;
use tokio::time;

use crate::copy_selection::SelectionEdgeScrollRequest;
use crate::input::DecodedInput;
use crate::input::InputDecoder;
use crate::input::InputIdleTimeout;
use crate::pane::mouse;
use crate::renderer::ClientPresentationSnapshot;
use crate::renderer::ClientRenderOutcome;
use crate::renderer::ClientRenderer;
use crate::session::attach::AttachedSession;
use crate::stdout_worker::StdoutSender;
use crate::stdout_worker::StdoutWorker;
use crate::terminal::TerminalGuard;

const RESIZE_POLL_INTERVAL: Duration = Duration::from_millis(250);
const AMBIGUOUS_INPUT_TIMEOUT: Duration = Duration::from_millis(50);
const SELECTION_EDGE_SCROLL_INTERVAL: Duration = Duration::from_millis(50);
const STDIN_BUFFER_SIZE: usize = 8192;
const CONTROL_REQUEST_CHANNEL_LIMIT: usize = 128;
const INPUT_REQUEST_CHANNEL_LIMIT: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientInputSend {
    Accepted,
    Closed,
}

impl RenderSink for StdoutSender {
    fn send_render(&self, transaction: Vec<u8>) -> rootcause::Result<()> {
        Self::send_render(self, transaction)
    }
}

/// Start or attach to a muxr session and run an interactive client.
///
/// # Errors
/// - The session paths cannot be resolved.
/// - The server cannot be started or attached.
/// - The current terminal size cannot be read.
/// - Terminal input/output or protocol IO fails.
pub fn start(session: &SessionName, server_executable: &Path, external_layout: Option<&Path>) -> rootcause::Result<()> {
    tokio::runtime::Runtime::new()
        .context("failed to build muxr tokio runtime")?
        .block_on(async {
            let muxr_config = MuxrConfig::new()?;
            let terminal_size = crate::terminal::current_terminal_size()?;
            let pane_size = crate::terminal::pane_size_for_terminal(muxr_config.tab_bar.width, &terminal_size)?;

            let attached_session =
                crate::session::attach::open_session(session, pane_size.clone(), server_executable, external_layout)
                    .await?;

            run_interactive(&muxr_config, attached_session, terminal_size).await
        })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DroppableSendOutcome {
    Closed,
    Dropped,
    Sent,
}

pub fn send_droppable_request(input_sender: &Sender<ClientRequest>, request: ClientRequest) -> DroppableSendOutcome {
    match input_sender.try_send(request) {
        Ok(()) => DroppableSendOutcome::Sent,
        Err(tokio::sync::mpsc::error::TrySendError::Full(request)) => {
            drop(request);

            DroppableSendOutcome::Dropped
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(request)) => {
            drop(request);

            DroppableSendOutcome::Closed
        }
    }
}

pub fn send_edge_scroll_request(
    input_sender: &Sender<ClientRequest>,
    renderer: &mut ClientRenderer,
    request: SelectionEdgeScrollRequest,
) -> ClientInputSend {
    let (pending, request) = request.into_parts();

    match send_droppable_request(input_sender, request) {
        DroppableSendOutcome::Sent => {
            // One queued edge-scroll request must be paired with one moved viewport and its render before another
            // request is queued; otherwise coalesced renders can skip selected content rows.
            renderer.mark_selection_edge_scroll_sent(pending);

            ClientInputSend::Accepted
        }
        DroppableSendOutcome::Dropped => ClientInputSend::Accepted,
        DroppableSendOutcome::Closed => ClientInputSend::Closed,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum StdinRead {
    Bytes(Vec<u8>),
    Eof,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ClientInputAction {
    CopySelection,
    CopySelectionInline,
    ClearSelection,
    Mouse(ClientMouseEvent),
}

#[derive(Debug)]
enum ClientInputCmd {
    Action(ClientInputAction),
    Barrier(SyncSender<()>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputCmdReceiverState {
    Open,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LocalActionCompletion {
    Wait,
    #[cfg(test)]
    Skip,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InteractiveFlow {
    Continue,
    Stop,
}

struct RenderCoordinator {
    committed: Option<ClientPresentationSnapshot>,
    in_flight: Option<ClientPresentationSnapshot>,
}

impl RenderCoordinator {
    const fn new() -> Self {
        Self {
            committed: None,
            in_flight: None,
        }
    }

    fn complete(&mut self, renderer: &mut ClientRenderer, output: &impl RenderSink) -> rootcause::Result<()> {
        let completed = self
            .in_flight
            .take()
            .ok_or_else(|| report!("Client stdout completed an unknown render"))?;

        renderer.acknowledge_presentation(&completed);
        self.committed = Some(completed);

        self.submit(renderer, output)
    }

    fn submit(&mut self, renderer: &mut ClientRenderer, output: &impl RenderSink) -> rootcause::Result<()> {
        // A write completion can also trigger tooltip restoration before the resized frame arrives.
        if self.in_flight.is_some() || renderer.is_waiting_for_resize()? {
            return Ok(());
        }

        let snapshot = renderer.presentation_snapshot();

        let Some(transaction) = renderer.encode_presentation(self.committed.as_ref(), &snapshot)? else {
            return Ok(());
        };

        output.send_render(transaction)?;
        self.in_flight = Some(snapshot);

        Ok(())
    }
}

trait RenderSink {
    fn send_render(&self, transaction: Vec<u8>) -> rootcause::Result<()>;
}

async fn run_interactive(
    muxr_config: &MuxrConfig,
    mut attached_session: AttachedSession,
    initial_size: TerminalSize,
) -> rootcause::Result<()> {
    let _terminal_guard = TerminalGuard::enable_if_terminal()?;

    let (control_sender, control_receiver) = tokio::sync::mpsc::channel(CONTROL_REQUEST_CHANNEL_LIMIT);

    let (input_cmd_sender, mut input_cmd_receiver) = tokio::sync::mpsc::channel(INPUT_REQUEST_CHANNEL_LIMIT);

    let (input_request_sender, input_receiver) = tokio::sync::mpsc::channel(INPUT_REQUEST_CHANNEL_LIMIT);

    let stdin_handle = spawn_stdin_forwarder(
        muxr_config.keybindings.clone(),
        input_cmd_sender,
        input_request_sender.clone(),
    );

    let (size_sender, mut sizes) = watch::channel(initial_size.clone());
    let resize_handle = spawn_resize_forwarder(control_sender.clone(), muxr_config.tab_bar.width, size_sender);

    let writer = attached_session.writer;

    let writer_handle =
        tokio::spawn(async move { forward_client_requests(writer, control_receiver, input_receiver).await });

    let (stdout_sender, _stdout_worker, mut stdout_failure_receiver, mut stdout_completion_receiver) =
        StdoutWorker::spawn();

    let mut renderer = ClientRenderer::new(muxr_config, attached_session.layout, attached_session.pane_regions);
    renderer.resize(initial_size);
    renderer.sync_mouse_capture_logical();
    let mut render_coordinator = RenderCoordinator::new();

    let mut edge_scroll_tick = edge_scroll_interval()?;

    let mut input_cmd_receiver_state = InputCmdReceiverState::Open;

    loop {
        let deadline = renderer.hover.deadline();

        tokio::select! {
            () = time::sleep_until(deadline.unwrap_or_else(time::Instant::now)), if deadline.is_some() => {
                renderer.hover.expire(time::Instant::now());
                render_coordinator.submit(&mut renderer, &stdout_sender)?;
            },
            Ok(()) = sizes.changed() => {
                renderer.resize(sizes.borrow_and_update().clone());
                render_coordinator.submit(&mut renderer, &stdout_sender)?;
            },
            event = attached_session.reader.recv_event() => {
                let Some(event) = event? else {
                    break;
                };
                if self::handle_server_event(
                    event,
                    &control_sender,
                    &mut renderer,
                    &mut render_coordinator,
                    &stdout_sender,
                ).await?
                    == InteractiveFlow::Stop
                {
                    break;
                }
            },
            cmd = input_cmd_receiver.recv(), if input_cmd_receiver_state == InputCmdReceiverState::Open => {
                let Some(cmd) = cmd else {
                    input_cmd_receiver_state = InputCmdReceiverState::Closed;
                    continue;
                };
                let action = match cmd {
                    ClientInputCmd::Action(action) => action,
                    ClientInputCmd::Barrier(completed) => {
                        let _sent = completed.send(());
                        continue;
                    }
                };
                let passive = matches!(action, ClientInputAction::Mouse(event) if mouse::is_passive_motion(event));
                let previous_hover = renderer.hover;
                if self::handle_client_input_action(action, muxr_config, &input_request_sender, &mut renderer).await? == ClientInputSend::Closed {
                    break;
                }
                // Passive movement can only remove an overlay. Avoid diffing the whole frame per cell.
                if !passive || renderer.hover.has_visible_change_since(previous_hover) {
                    render_coordinator.submit(&mut renderer, &stdout_sender)?;
                }
            },
            _ = edge_scroll_tick.tick(), if renderer.selection_edge_drag() == crate::renderer::SelectionEdgeDrag::Active => {
                if self::send_selection_edge_scroll_request(&input_request_sender, &mut renderer) == ClientInputSend::Closed {
                    break;
                }
            },
            stdout_failure = &mut stdout_failure_receiver => {
                let error = stdout_failure.unwrap_or_else(|_| "stdout worker stopped unexpectedly".to_owned());
                return Err(report!("Client stdout worker failed").attach(error));
            },
            completed = stdout_completion_receiver.recv() => {
                if completed.is_none() {
                    return Err(report!("Client stdout completion worker stopped unexpectedly"));
                }
                render_coordinator.complete(&mut renderer, &stdout_sender)?;
            },
            else => {
                if input_cmd_receiver_state == InputCmdReceiverState::Closed {
                    break;
                }
            }
        }
    }

    writer_handle.abort();
    drop(writer_handle.await);
    drop(stdin_handle);
    drop(resize_handle);

    Ok(())
}

fn edge_scroll_interval() -> rootcause::Result<Interval> {
    let edge_scroll_tick_start = tokio::time::Instant::now()
        .checked_add(SELECTION_EDGE_SCROLL_INTERVAL)
        .ok_or_else(|| report!("Selection edge scroll interval overflowed"))?;

    let mut edge_scroll_tick = time::interval_at(edge_scroll_tick_start, SELECTION_EDGE_SCROLL_INTERVAL);
    edge_scroll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    Ok(edge_scroll_tick)
}

async fn handle_server_event(
    event: ServerEvent,
    control_sender: &Sender<ClientRequest>,
    renderer: &mut ClientRenderer,
    render_coordinator: &mut RenderCoordinator,
    stdout_sender: &StdoutSender,
) -> rootcause::Result<InteractiveFlow> {
    match event {
        ServerEvent::Deleted | ServerEvent::Detached => Ok(InteractiveFlow::Stop),
        ServerEvent::Error(error) => Err(report!("Server returned error")
            .attach(format!("code={}", error.code()))
            .attach(format!("msg={}", error.msg()))),
        ServerEvent::Ping => Ok(if control_sender.send(ClientRequest::Pong).await.is_ok() {
            InteractiveFlow::Continue
        } else {
            InteractiveFlow::Stop
        }),
        ServerEvent::Layout(next_layout) => {
            renderer.apply_layout(next_layout);
            render_coordinator.submit(renderer, stdout_sender)?;

            Ok(InteractiveFlow::Continue)
        }
        ServerEvent::SidebarLayout(next_layout) => {
            renderer.apply_sidebar_layout_logical(next_layout);
            render_coordinator.submit(renderer, stdout_sender)?;

            Ok(InteractiveFlow::Continue)
        }
        ServerEvent::PaneRegions(next_regions) => {
            renderer.apply_pane_regions_logical(next_regions);
            render_coordinator.submit(renderer, stdout_sender)?;

            Ok(InteractiveFlow::Continue)
        }
        ServerEvent::Render(update) => {
            handle_render_event(update, control_sender, renderer, render_coordinator, stdout_sender).await
        }
        ServerEvent::ScrollPaneLineResult {
            position,
            direction,
            movement,
        } => {
            renderer.apply_scroll_pane_line_result(position, direction, movement);

            Ok(InteractiveFlow::Continue)
        }
        ServerEvent::Attached(_) | ServerEvent::Pong => Ok(InteractiveFlow::Continue),
    }
}

async fn handle_render_event(
    update: RenderUpdate,
    control_sender: &Sender<ClientRequest>,
    renderer: &mut ClientRenderer,
    render_coordinator: &mut RenderCoordinator,
    stdout_sender: &StdoutSender,
) -> rootcause::Result<InteractiveFlow> {
    match renderer.apply_render_logical(update)? {
        ClientRenderOutcome::Drawn => {
            render_coordinator.submit(renderer, stdout_sender)?;

            Ok(InteractiveFlow::Continue)
        }
        ClientRenderOutcome::NeedsResync => Ok(if control_sender.send(ClientRequest::RenderResync).await.is_ok() {
            InteractiveFlow::Continue
        } else {
            InteractiveFlow::Stop
        }),
    }
}

async fn handle_client_input_action(
    action: ClientInputAction,
    muxr_config: &MuxrConfig,
    input_sender: &Sender<ClientRequest>,
    renderer: &mut ClientRenderer,
) -> rootcause::Result<ClientInputSend> {
    // ClearSelection precedes ordinary keys, bytes and paste. Local copy shortcuts bypass it.
    if !matches!(action, ClientInputAction::Mouse(_)) {
        renderer.hover.dismiss();
    }

    match action {
        ClientInputAction::CopySelection => {
            renderer.copy_selection()?;

            Ok(ClientInputSend::Accepted)
        }
        ClientInputAction::CopySelectionInline => {
            renderer.copy_selection_inline()?;

            Ok(ClientInputSend::Accepted)
        }
        ClientInputAction::ClearSelection => {
            renderer.clear_selection();

            Ok(ClientInputSend::Accepted)
        }
        ClientInputAction::Mouse(event) => {
            mouse::handle_mouse_input_action(muxr_config, event, input_sender, renderer).await
        }
    }
}

fn send_selection_edge_scroll_request(
    input_sender: &Sender<ClientRequest>,
    renderer: &mut ClientRenderer,
) -> ClientInputSend {
    let Some(request) = renderer.selection_edge_scroll_request() else {
        return ClientInputSend::Accepted;
    };

    send_edge_scroll_request(input_sender, renderer, request)
}

async fn forward_client_requests(
    mut writer: ClientRequestWriter,
    mut control_receiver: Receiver<ClientRequest>,
    mut input_receiver: Receiver<ClientRequest>,
) -> rootcause::Result<()> {
    let mut control_closed = false;
    let mut input_closed = false;

    loop {
        if control_closed && input_closed {
            break;
        }

        tokio::select! {
            biased;
            request = control_receiver.recv(), if !control_closed => match request {
                Some(request) => {
                    if writer.send_request(&request).await.is_err() {
                        break;
                    }
                }
                None => control_closed = true,
            },
            request = input_receiver.recv(), if !input_closed => match request {
                Some(request) => {
                    if writer.send_request(&request).await.is_err() {
                        break;
                    }
                }
                None => input_closed = true,
            },
        }
    }

    Ok(())
}

fn spawn_stdin_forwarder(
    keybindings: KeybindingsConfig,
    cmd_sender: Sender<ClientInputCmd>,
    request_sender: Sender<ClientRequest>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let (read_sender, read_receiver) = std::sync::mpsc::channel();
        drop(spawn_stdin_reader(read_sender));
        let mut decoder = InputDecoder::with_keybindings(keybindings.clone());

        loop {
            // Ambiguous escape prefixes need an idle timeout. Bracketed paste waits for its terminator so slow
            // multi-chunk paste cannot leak raw paste markers into the PTY.
            let read = if decoder.idle_timeout() == InputIdleTimeout::Needed {
                match read_receiver.recv_timeout(AMBIGUOUS_INPUT_TIMEOUT) {
                    Ok(read) => read,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if send_decoded_input_with_ordering(
                            &keybindings,
                            &cmd_sender,
                            &request_sender,
                            decoder.finalize(),
                            LocalActionCompletion::Wait,
                        ) == ClientInputSend::Closed
                        {
                            break;
                        }

                        continue;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => StdinRead::Eof,
                }
            } else {
                read_receiver.recv().unwrap_or(StdinRead::Eof)
            };

            match read {
                StdinRead::Bytes(bytes) => {
                    if send_decoded_input_with_ordering(
                        &keybindings,
                        &cmd_sender,
                        &request_sender,
                        decoder.decode(&bytes),
                        LocalActionCompletion::Wait,
                    ) == ClientInputSend::Closed
                    {
                        break;
                    }
                }
                StdinRead::Eof => {
                    if send_decoded_input_with_ordering(
                        &keybindings,
                        &cmd_sender,
                        &request_sender,
                        decoder.finalize(),
                        LocalActionCompletion::Wait,
                    ) == ClientInputSend::Closed
                    {
                        break;
                    }

                    // EOF detach follows any queued stdin bytes so piped cmds like `exit\n` reach the shell first.
                    drop(request_sender.blocking_send(ClientRequest::Detach));
                    break;
                }
            }
        }
    })
}

fn spawn_stdin_reader(sender: std::sync::mpsc::Sender<StdinRead>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut buffer = [0; STDIN_BUFFER_SIZE];

        loop {
            match stdin.read(&mut buffer) {
                Ok(0) | Err(_) => {
                    drop(sender.send(StdinRead::Eof));
                    break;
                }
                Ok(bytes_read) => {
                    let Some(bytes) = buffer.get(..bytes_read) else {
                        drop(sender.send(StdinRead::Eof));
                        break;
                    };

                    if sender.send(StdinRead::Bytes(bytes.to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    })
}

#[cfg(test)]
fn send_decoded_input(
    cmd_sender: &Sender<ClientInputCmd>,
    request_sender: &Sender<ClientRequest>,
    decoded: Vec<DecodedInput>,
) -> ClientInputSend {
    let keybindings = MuxrConfig::new().unwrap().keybindings;

    crate::runtime::send_decoded_input_with_ordering(
        &keybindings,
        cmd_sender,
        request_sender,
        decoded,
        LocalActionCompletion::Skip,
    )
}

fn send_decoded_input_with_ordering(
    keybindings: &KeybindingsConfig,
    cmd_sender: &Sender<ClientInputCmd>,
    request_sender: &Sender<ClientRequest>,
    decoded: Vec<DecodedInput>,
    local_action_completion: LocalActionCompletion,
) -> ClientInputSend {
    let mut selection_reset_sent = false;
    let mut pending_input = Vec::new();

    for decoded in decoded {
        if send_decoded_event(
            keybindings,
            cmd_sender,
            request_sender,
            decoded,
            &mut pending_input,
            local_action_completion,
            &mut selection_reset_sent,
        ) == ClientInputSend::Closed
        {
            return ClientInputSend::Closed;
        }
    }

    send_pending_input(
        cmd_sender,
        request_sender,
        &mut pending_input,
        local_action_completion,
        &mut selection_reset_sent,
    )
}

fn send_decoded_event(
    keybindings: &KeybindingsConfig,
    cmd_sender: &Sender<ClientInputCmd>,
    request_sender: &Sender<ClientRequest>,
    decoded: DecodedInput,
    pending_input: &mut Vec<u8>,
    local_action_completion: LocalActionCompletion,
    selection_reset_sent: &mut bool,
) -> ClientInputSend {
    match decoded {
        DecodedInput::Input(bytes) => pending_input.extend(bytes),
        DecodedInput::Key(key) => {
            return send_key_input(
                keybindings,
                cmd_sender,
                request_sender,
                key,
                pending_input,
                local_action_completion,
                selection_reset_sent,
            );
        }
        DecodedInput::Mouse(event) => {
            return send_mouse_input(
                cmd_sender,
                event,
                pending_input,
                request_sender,
                local_action_completion,
                selection_reset_sent,
            );
        }
        DecodedInput::Paste(bytes) => {
            return send_paste_input(
                cmd_sender,
                request_sender,
                bytes,
                pending_input,
                local_action_completion,
                selection_reset_sent,
            );
        }
    }

    ClientInputSend::Accepted
}

fn send_key_input(
    keybindings: &KeybindingsConfig,
    cmd_sender: &Sender<ClientInputCmd>,
    request_sender: &Sender<ClientRequest>,
    key: ClientKey,
    pending_input: &mut Vec<u8>,
    local_action_completion: LocalActionCompletion,
    selection_reset_sent: &mut bool,
) -> ClientInputSend {
    if let Some(action) = keybindings.resolve_local(&key) {
        if send_pending_input(
            cmd_sender,
            request_sender,
            pending_input,
            local_action_completion,
            selection_reset_sent,
        ) == ClientInputSend::Closed
        {
            return ClientInputSend::Closed;
        }

        let action = match action {
            LocalKeybindingAction::CopySelection => ClientInputAction::CopySelection,
            LocalKeybindingAction::CopySelectionInline => ClientInputAction::CopySelectionInline,
        };

        return send_input_action(cmd_sender, action, local_action_completion);
    }

    if let Some(byte) = plain_input_byte(keybindings, &key) {
        pending_input.push(byte);

        return ClientInputSend::Accepted;
    }

    if send_pending_input(
        cmd_sender,
        request_sender,
        pending_input,
        local_action_completion,
        selection_reset_sent,
    ) == ClientInputSend::Closed
    {
        return ClientInputSend::Closed;
    }

    if clear_selection_before_input(cmd_sender, local_action_completion, selection_reset_sent)
        == ClientInputSend::Closed
    {
        return ClientInputSend::Closed;
    }

    if request_sender.blocking_send(ClientRequest::Key(key)).is_err() {
        return ClientInputSend::Closed;
    }

    ClientInputSend::Accepted
}

fn send_mouse_input(
    cmd_sender: &Sender<ClientInputCmd>,
    event: ClientMouseEvent,
    pending_input: &mut Vec<u8>,
    request_sender: &Sender<ClientRequest>,
    local_action_completion: LocalActionCompletion,
    selection_reset_sent: &mut bool,
) -> ClientInputSend {
    if send_pending_input(
        cmd_sender,
        request_sender,
        pending_input,
        local_action_completion,
        selection_reset_sent,
    ) == ClientInputSend::Closed
    {
        return ClientInputSend::Closed;
    }

    *selection_reset_sent = false;
    let action = ClientInputAction::Mouse(event);

    if crate::pane::mouse::MouseEventDrop::from(event) == crate::pane::mouse::MouseEventDrop::Droppable {
        send_droppable_input_action(cmd_sender, action, local_action_completion)
    } else {
        send_input_action(cmd_sender, action, local_action_completion)
    }
}

fn send_paste_input(
    cmd_sender: &Sender<ClientInputCmd>,
    request_sender: &Sender<ClientRequest>,
    bytes: Vec<u8>,
    pending_input: &mut Vec<u8>,
    local_action_completion: LocalActionCompletion,
    selection_reset_sent: &mut bool,
) -> ClientInputSend {
    if send_pending_input(
        cmd_sender,
        request_sender,
        pending_input,
        local_action_completion,
        selection_reset_sent,
    ) == ClientInputSend::Closed
    {
        return ClientInputSend::Closed;
    }

    if clear_selection_before_input(cmd_sender, local_action_completion, selection_reset_sent)
        == ClientInputSend::Closed
    {
        return ClientInputSend::Closed;
    }

    if request_sender.blocking_send(ClientRequest::Paste(bytes)).is_err() {
        return ClientInputSend::Closed;
    }

    ClientInputSend::Accepted
}

fn send_pending_input(
    cmd_sender: &Sender<ClientInputCmd>,
    request_sender: &Sender<ClientRequest>,
    pending_input: &mut Vec<u8>,
    local_action_completion: LocalActionCompletion,
    selection_reset_sent: &mut bool,
) -> ClientInputSend {
    if pending_input.is_empty() {
        return ClientInputSend::Accepted;
    }

    if clear_selection_before_input(cmd_sender, local_action_completion, selection_reset_sent)
        == ClientInputSend::Closed
    {
        return ClientInputSend::Closed;
    }

    // Transfer the existing allocation to the request and reset the pending buffer without copying its bytes.
    if request_sender
        .blocking_send(ClientRequest::Input(mem::take(pending_input)))
        .is_err()
    {
        return ClientInputSend::Closed;
    }

    ClientInputSend::Accepted
}

fn plain_input_byte(keybindings: &KeybindingsConfig, key: &ClientKey) -> Option<u8> {
    if keybindings.resolve(KeybindingMode::Normal, key).is_some()
        || keybindings.resolve(KeybindingMode::Resize, key).is_some()
    {
        return None;
    }

    if key.modifiers != ClientKeyModifiers::NONE {
        return None;
    }

    let ClientKeyCode::Char(character) = key.code else {
        return None;
    };

    if !character.is_ascii() || character.is_ascii_control() {
        return None;
    }

    let byte = u8::try_from(u32::from(character)).ok()?;

    (key.raw_bytes.as_slice() == slice::from_ref(&byte)).then_some(byte)
}

fn clear_selection_before_input(
    cmd_sender: &Sender<ClientInputCmd>,
    local_action_completion: LocalActionCompletion,
    selection_reset_sent: &mut bool,
) -> ClientInputSend {
    if *selection_reset_sent {
        return ClientInputSend::Accepted;
    }

    let result = send_input_action(cmd_sender, ClientInputAction::ClearSelection, local_action_completion);

    if result == ClientInputSend::Accepted {
        *selection_reset_sent = true;
    }

    result
}

fn send_droppable_input_action(
    cmd_sender: &Sender<ClientInputCmd>,
    action: ClientInputAction,
    local_action_completion: LocalActionCompletion,
) -> ClientInputSend {
    match cmd_sender.try_send(ClientInputCmd::Action(action)) {
        Ok(()) => match local_action_completion {
            LocalActionCompletion::Wait => crate::runtime::send_input_action_barrier(cmd_sender),
            #[cfg(test)]
            LocalActionCompletion::Skip => ClientInputSend::Accepted,
        },
        Err(tokio::sync::mpsc::error::TrySendError::Full(action)) => {
            drop(action);

            ClientInputSend::Accepted
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(action)) => {
            drop(action);

            ClientInputSend::Closed
        }
    }
}

fn send_input_action(
    cmd_sender: &Sender<ClientInputCmd>,
    action: ClientInputAction,
    local_action_completion: LocalActionCompletion,
) -> ClientInputSend {
    if cmd_sender.blocking_send(ClientInputCmd::Action(action)).is_err() {
        return ClientInputSend::Closed;
    }

    match local_action_completion {
        LocalActionCompletion::Wait => crate::runtime::send_input_action_barrier(cmd_sender),
        #[cfg(test)]
        LocalActionCompletion::Skip => ClientInputSend::Accepted,
    }
}

fn send_input_action_barrier(cmd_sender: &Sender<ClientInputCmd>) -> ClientInputSend {
    let (completed_sender, completed_receiver) = std::sync::mpsc::sync_channel(0);

    if cmd_sender
        .blocking_send(ClientInputCmd::Barrier(completed_sender))
        .is_err()
    {
        return ClientInputSend::Closed;
    }

    if completed_receiver.recv().is_err() {
        return ClientInputSend::Closed;
    }

    ClientInputSend::Accepted
}

fn spawn_resize_forwarder(
    sender: Sender<ClientRequest>,
    tab_bar_width: u16,
    sizes: tokio::sync::watch::Sender<TerminalSize>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let Ok(mut last_size) = crate::terminal::pane_size_for_terminal(tab_bar_width, &sizes.borrow()) else {
            return;
        };

        loop {
            if sender.is_closed() {
                break;
            }

            thread::sleep(RESIZE_POLL_INTERVAL);

            let Ok(next_terminal_size) = crate::terminal::current_terminal_size() else {
                break;
            };

            // Resize requests use the pane viewport, because left-side host-terminal columns are reserved for tab UI.
            let Ok(next_size) = crate::terminal::pane_size_for_terminal(tab_bar_width, &next_terminal_size) else {
                break;
            };

            // Several narrow window widths map to the same one-column pane viewport.
            let resized = *sizes.borrow() != next_terminal_size;

            if resized && sizes.send(next_terminal_size).is_err() {
                break;
            }

            if next_size == last_size {
                continue;
            }

            if sender.blocking_send(ClientRequest::Resize(next_size.clone())).is_err() {
                break;
            }

            last_size = next_size;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::path::Path;

    use muxr_core::ClientKey;
    use muxr_core::ClientKeyCode;
    use muxr_core::ClientKeyModifiers;
    use muxr_core::ClientMouseEventPhase;
    use muxr_core::ClientMousePosition;
    use muxr_core::LayoutSnapshot;
    use muxr_core::PaneId;
    use muxr_core::PaneRegionsSnapshot;
    use muxr_core::PaneScrollDirection;
    use muxr_core::PaneSnapshot;
    use muxr_core::SessionPaths;
    use muxr_core::TabId;
    use muxr_core::TabSnapshot;
    use muxr_transport::ClientConnection;
    use muxr_transport::ServerListener;
    use test_that::prelude::*;

    use super::*;
    use crate::copy_selection::SelectionInput;
    use crate::copy_selection::test_helpers as copy_selection_test_helpers;
    use crate::terminal::SynchronizedOutput;

    #[derive(Default)]
    struct RecordingRenderSink {
        transactions: RefCell<Vec<Vec<u8>>>,
    }

    impl RecordingRenderSink {
        fn len(&self) -> usize {
            self.transactions.borrow().len()
        }

        fn transaction(&self, index: usize) -> rootcause::Result<Vec<u8>> {
            self.transactions
                .borrow()
                .get(index)
                .cloned()
                .ok_or_else(|| report!("Coordinator test transaction is missing").attach(format!("index={index}")))
        }
    }

    impl RenderSink for RecordingRenderSink {
        fn send_render(&self, transaction: Vec<u8>) -> rootcause::Result<()> {
            self.transactions.borrow_mut().push(transaction);

            Ok(())
        }
    }

    #[test]
    fn test_render_coordinator_when_logical_state_changes_in_flight_emits_one_delta_after_completion()
    -> rootcause::Result<()> {
        let mut renderer = ClientRenderer::with_synchronized_output(
            layout_snapshot()?,
            pane_regions_snapshot()?,
            SynchronizedOutput::Csi,
        );

        let mut coordinator = RenderCoordinator::new();
        let output = RecordingRenderSink::default();

        renderer.apply_render_logical(muxr_core::RenderUpdate::Baseline(render_baseline()?))?;
        coordinator.submit(&mut renderer, &output)?;

        assert_that!(output.len(), eq(1));

        renderer.apply_selection_input_logical(SelectionInput::Start(ClientMousePosition { row: 0, col: 0 }))?;
        renderer.apply_selection_input_logical(SelectionInput::Update(ClientMousePosition { row: 0, col: 1 }))?;
        coordinator.submit(&mut renderer, &output)?;

        assert_that!(output.len(), eq(1));

        coordinator.complete(&mut renderer, &output)?;

        assert_that!(output.len(), eq(2));

        let initial = String::from_utf8(output.transaction(0)?)?;
        let delta = String::from_utf8(output.transaction(1)?)?;

        assert_that!(initial, contains_substring("/tmp"));
        assert_that!(delta, not(contains_substring("/tmp")));
        assert_that!(delta, not(contains_substring("\x1b[2J")));

        coordinator.complete(&mut renderer, &output)?;

        assert_that!(output.len(), eq(2));

        Ok(())
    }

    #[test]
    fn test_forward_client_requests_when_input_queue_is_ready_sends_control_first() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (_, paths) = session_paths(tempdir.path(), "work")?;
            fs::create_dir_all(&paths.root)?;
            let listener = ServerListener::bind(&paths.socket)?;

            let server_handle = tokio::spawn(async move {
                let mut connection = listener.accept().await?;

                let Some(request) = connection.recv_request().await? else {
                    return Err(report!("Expected forwarded client request"));
                };

                Ok::<ClientRequest, rootcause::Report>(request)
            });

            let connection = ClientConnection::connect(&paths.socket).await?;
            let (_reader, writer) = connection.split();
            let (control_sender, control_receiver) = tokio::sync::mpsc::channel(1);
            let (input_sender, input_receiver) = tokio::sync::mpsc::channel(1);

            assert_that!(input_sender.try_send(ClientRequest::Input(vec![b'a'])), ok(eq(())));
            assert_that!(input_sender.try_send(ClientRequest::Input(vec![b'b'])), err(anything()));
            assert_that!(control_sender.try_send(ClientRequest::Pong), ok(eq(())));

            let writer_handle = tokio::spawn(crate::runtime::tests::forward_client_requests(
                writer,
                control_receiver,
                input_receiver,
            ));

            let first_request = server_handle
                .await
                .map_err(|error| report!("Forward test socket task panicked").attach(format!("{error}")))??;

            assert_that!(first_request, eq(ClientRequest::Pong));

            drop(control_sender);
            drop(input_sender);

            writer_handle
                .await
                .map_err(|error| report!("Forward test writer task panicked").attach(format!("{error}")))??;

            Ok(())
        })
    }

    #[test]
    fn test_forward_client_requests_when_stdin_requests_are_mixed_sends_input_queue_in_order() -> rootcause::Result<()>
    {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (_, paths) = session_paths(tempdir.path(), "work")?;
            fs::create_dir_all(&paths.root)?;
            let listener = ServerListener::bind(&paths.socket)?;

            let server_handle = tokio::spawn(async move {
                let mut connection = listener.accept().await?;
                let mut requests = Vec::new();

                for _ in 0..3 {
                    let Some(request) = connection.recv_request().await? else {
                        return Err(report!("Expected forwarded stdin request"));
                    };

                    requests.push(request);
                }

                Ok::<Vec<ClientRequest>, rootcause::Report>(requests)
            });

            let connection = ClientConnection::connect(&paths.socket).await?;
            let (_reader, writer) = connection.split();
            let (control_sender, control_receiver) = tokio::sync::mpsc::channel(1);
            let (input_sender, input_receiver) = tokio::sync::mpsc::channel(3);

            let key = ClientKey {
                code: ClientKeyCode::Char('E'),
                modifiers: ClientKeyModifiers::SHIFT_ALT,
                raw_bytes: b"\x1bE".to_vec(),
            };

            assert_that!(input_sender.try_send(ClientRequest::Input(b"a".to_vec())), ok(eq(())));
            assert_that!(input_sender.try_send(ClientRequest::Key(key.clone())), ok(eq(())));
            assert_that!(input_sender.try_send(ClientRequest::Input(b"b".to_vec())), ok(eq(())));

            drop(control_sender);
            drop(input_sender);

            let writer_handle = tokio::spawn(crate::runtime::tests::forward_client_requests(
                writer,
                control_receiver,
                input_receiver,
            ));

            let requests = server_handle
                .await
                .map_err(|error| report!("Forward order test socket task panicked").attach(format!("{error}")))??;

            assert_that!(
                requests,
                eq(vec![
                    ClientRequest::Input(b"a".to_vec()),
                    ClientRequest::Key(key),
                    ClientRequest::Input(b"b".to_vec()),
                ])
            );

            writer_handle
                .await
                .map_err(|error| report!("Forward order test writer task panicked").attach(format!("{error}")))??;

            Ok(())
        })
    }

    #[test]
    fn test_forward_client_requests_when_stdin_detach_follows_input_sends_input_before_detach() -> rootcause::Result<()>
    {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (_, paths) = session_paths(tempdir.path(), "work")?;
            fs::create_dir_all(&paths.root)?;
            let listener = ServerListener::bind(&paths.socket)?;

            let server_handle = tokio::spawn(async move {
                let mut connection = listener.accept().await?;
                let mut requests = Vec::new();

                for _ in 0..2 {
                    let Some(request) = connection.recv_request().await? else {
                        return Err(report!("Expected forwarded stdin detach request"));
                    };

                    requests.push(request);
                }

                Ok::<Vec<ClientRequest>, rootcause::Report>(requests)
            });

            let connection = ClientConnection::connect(&paths.socket).await?;
            let (_reader, writer) = connection.split();
            let (control_sender, control_receiver) = tokio::sync::mpsc::channel(1);
            let (input_sender, input_receiver) = tokio::sync::mpsc::channel(2);

            assert_that!(
                input_sender.try_send(ClientRequest::Input(b"exit\n".to_vec())),
                ok(eq(()))
            );
            assert_that!(input_sender.try_send(ClientRequest::Detach), ok(eq(())));

            drop(control_sender);
            drop(input_sender);

            let writer_handle = tokio::spawn(crate::runtime::tests::forward_client_requests(
                writer,
                control_receiver,
                input_receiver,
            ));

            let requests = server_handle
                .await
                .map_err(|error| report!("Forward EOF test socket task panicked").attach(format!("{error}")))??;

            assert_that!(
                requests,
                eq(vec![ClientRequest::Input(b"exit\n".to_vec()), ClientRequest::Detach])
            );

            writer_handle
                .await
                .map_err(|error| report!("Forward EOF test writer task panicked").attach(format!("{error}")))??;

            Ok(())
        })
    }

    #[test]
    fn test_send_decoded_input_when_key_arrives_clears_selection_once_and_preserves_request_order() {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, mut request_receiver) = tokio::sync::mpsc::channel(3);

        let key = ClientKey {
            code: ClientKeyCode::Char('E'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: b"\x1bE".to_vec(),
        };

        assert_that!(
            send_decoded_input(
                &cmd_sender,
                &request_sender,
                vec![
                    DecodedInput::Input(b"a".to_vec()),
                    DecodedInput::Key(key.clone()),
                    DecodedInput::Input(b"b".to_vec()),
                ],
            ),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            request_receiver.blocking_recv(),
            eq(Some(ClientRequest::Input(b"a".to_vec())))
        );
        assert_that!(request_receiver.blocking_recv(), eq(Some(ClientRequest::Key(key))));
        assert_that!(
            request_receiver.blocking_recv(),
            eq(Some(ClientRequest::Input(b"b".to_vec())))
        );
        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::ClearSelection))
            ),
            eq(true)
        );
        assert_that!(cmd_receiver.try_recv().is_err(), eq(true));
    }

    #[test]
    fn test_send_decoded_input_when_contiguous_plain_keys_arrive_batches_input() {
        let (cmd_sender, _cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, mut request_receiver) = tokio::sync::mpsc::channel(1);

        let key = |character| ClientKey {
            code: ClientKeyCode::Char(character),
            modifiers: ClientKeyModifiers::NONE,
            raw_bytes: vec![character as u8],
        };

        assert_that!(
            send_decoded_input(
                &cmd_sender,
                &request_sender,
                vec![
                    DecodedInput::Key(key('a')),
                    DecodedInput::Key(key('b')),
                    DecodedInput::Key(key('c')),
                ],
            ),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            request_receiver.blocking_recv(),
            eq(Some(ClientRequest::Input(b"abc".to_vec())))
        );
    }

    #[test]
    fn test_send_decoded_input_when_server_bound_plain_key_arrives_preserves_key_request() {
        let (cmd_sender, _cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, mut request_receiver) = tokio::sync::mpsc::channel(1);

        let key = ClientKey {
            code: ClientKeyCode::Char('h'),
            modifiers: ClientKeyModifiers::NONE,
            raw_bytes: b"h".to_vec(),
        };

        assert_that!(
            send_decoded_input(&cmd_sender, &request_sender, vec![DecodedInput::Key(key.clone())]),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(request_receiver.blocking_recv(), eq(Some(ClientRequest::Key(key))));
    }

    #[test]
    fn test_send_decoded_input_when_copy_precedes_key_keeps_copy_before_selection_reset() {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(2);
        let (request_sender, mut request_receiver) = tokio::sync::mpsc::channel(1);

        let key = ClientKey {
            code: ClientKeyCode::Char('E'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: b"\x1bE".to_vec(),
        };

        assert_that!(
            send_decoded_input(
                &cmd_sender,
                &request_sender,
                vec![
                    DecodedInput::Key(ClientKey {
                        code: ClientKeyCode::Char('C'),
                        modifiers: ClientKeyModifiers::SHIFT_ALT,
                        raw_bytes: b"\x1bC".to_vec(),
                    }),
                    DecodedInput::Key(key.clone()),
                ],
            ),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::CopySelection))
            ),
            eq(true)
        );
        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::ClearSelection))
            ),
            eq(true)
        );
        assert_that!(request_receiver.blocking_recv(), eq(Some(ClientRequest::Key(key))));
    }

    #[test]
    fn test_send_decoded_input_when_scrollback_editor_shortcut_arrives_sends_key_request() {
        let (cmd_sender, _cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, mut request_receiver) = tokio::sync::mpsc::channel(1);

        let key = ClientKey {
            code: ClientKeyCode::Char('S'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: b"\x1bS".to_vec(),
        };

        assert_that!(
            send_decoded_input(&cmd_sender, &request_sender, vec![DecodedInput::Key(key.clone())]),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(request_receiver.blocking_recv(), eq(Some(ClientRequest::Key(key))));
    }

    #[test]
    fn test_send_decoded_input_when_paste_arrives_uses_input_queue() {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, mut request_receiver) = tokio::sync::mpsc::channel(1);

        assert_that!(
            send_decoded_input(
                &cmd_sender,
                &request_sender,
                vec![DecodedInput::Paste(b"one\ntwo\n".to_vec())],
            ),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            matches!(
                cmd_receiver.try_recv(),
                Ok(ClientInputCmd::Action(ClientInputAction::ClearSelection))
            ),
            eq(true)
        );
        assert_that!(
            request_receiver.blocking_recv(),
            eq(Some(ClientRequest::Paste(b"one\ntwo\n".to_vec())))
        );
    }

    #[test]
    fn test_send_decoded_input_when_mouse_arrives_emits_local_mouse_action() {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, _request_receiver) = tokio::sync::mpsc::channel(1);

        let event = ClientMouseEvent {
            button: 0,
            phase: ClientMouseEventPhase::Press,
            position: muxr_core::ClientMousePosition { row: 4, col: 9 },
        };

        assert_that!(
            send_decoded_input(&cmd_sender, &request_sender, vec![DecodedInput::Mouse(event)]),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::Mouse(actual))) if actual == event
            ),
            eq(true)
        );
    }

    #[test]
    fn test_send_decoded_input_when_mouse_motion_action_queue_is_full_drops_without_blocking() -> rootcause::Result<()>
    {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, _request_receiver) = tokio::sync::mpsc::channel(1);

        assert_that!(
            cmd_sender.try_send(ClientInputCmd::Action(ClientInputAction::CopySelection)),
            ok(eq(()))
        );

        let event = ClientMouseEvent {
            button: 32,
            phase: ClientMouseEventPhase::Press,
            position: muxr_core::ClientMousePosition { row: 4, col: 9 },
        };

        let (result_sender, result_receiver) = std::sync::mpsc::channel();

        let handle = thread::spawn(move || {
            let _ = result_sender.send(send_decoded_input(
                &cmd_sender,
                &request_sender,
                vec![DecodedInput::Mouse(event)],
            ));
        });

        let result = match result_receiver.recv_timeout(Duration::from_secs(1)) {
            Ok(result) => result,
            Err(error) => {
                drop(cmd_receiver);

                handle
                    .join()
                    .map_err(|error| report!("Mouse input test thread panicked").attach(format!("{error:?}")))?;

                return Err(report!("Mouse motion blocked on full input-action queue").attach(format!("{error}")));
            }
        };

        assert_that!(result, eq(ClientInputSend::Accepted));
        assert_that!(
            matches!(
                cmd_receiver.try_recv(),
                Ok(ClientInputCmd::Action(ClientInputAction::CopySelection))
            ),
            eq(true)
        );
        assert_that!(cmd_receiver.try_recv(), err(anything()));

        handle
            .join()
            .map_err(|error| report!("Mouse input test thread panicked").attach(format!("{error:?}")))?;

        Ok(())
    }

    #[test]
    fn test_send_decoded_input_when_mouse_wheel_action_queue_is_full_waits_for_queue_space() -> rootcause::Result<()> {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, _request_receiver) = tokio::sync::mpsc::channel(1);

        assert_that!(
            cmd_sender.try_send(ClientInputCmd::Action(ClientInputAction::CopySelection)),
            ok(eq(()))
        );

        let event = ClientMouseEvent {
            button: 64,
            phase: ClientMouseEventPhase::Press,
            position: muxr_core::ClientMousePosition { row: 4, col: 9 },
        };

        let (result_sender, result_receiver) = std::sync::mpsc::channel();

        let handle = thread::spawn(move || {
            let _ = result_sender.send(send_decoded_input(
                &cmd_sender,
                &request_sender,
                vec![DecodedInput::Mouse(event)],
            ));
        });

        assert_that!(result_receiver.recv_timeout(Duration::from_millis(50)), err(anything()));
        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::CopySelection))
            ),
            eq(true)
        );
        assert_that!(
            result_receiver.recv_timeout(Duration::from_secs(1)),
            eq(Ok(ClientInputSend::Accepted))
        );
        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::Mouse(actual))) if actual == event
            ),
            eq(true)
        );

        handle
            .join()
            .map_err(|error| report!("Mouse input test thread panicked").attach(format!("{error:?}")))?;

        Ok(())
    }

    #[test]
    fn test_send_decoded_input_when_copy_selection_key_arrives_emits_local_action() {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, _request_receiver) = tokio::sync::mpsc::channel(1);

        let key = ClientKey {
            code: ClientKeyCode::Char('C'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: b"\x1bC".to_vec(),
        };

        assert_that!(
            send_decoded_input(&cmd_sender, &request_sender, vec![DecodedInput::Key(key)]),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::CopySelection))
            ),
            eq(true)
        );
    }

    #[test]
    fn test_send_decoded_input_when_inline_copy_selection_key_arrives_emits_local_action() {
        let (cmd_sender, mut cmd_receiver) = tokio::sync::mpsc::channel(1);
        let (request_sender, _request_receiver) = tokio::sync::mpsc::channel(1);

        let key = ClientKey {
            code: ClientKeyCode::Char('X'),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: b"\x1bX".to_vec(),
        };

        assert_that!(
            send_decoded_input(&cmd_sender, &request_sender, vec![DecodedInput::Key(key)]),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            matches!(
                cmd_receiver.blocking_recv(),
                Some(ClientInputCmd::Action(ClientInputAction::CopySelectionInline))
            ),
            eq(true)
        );
    }

    #[test]
    fn test_send_selection_edge_scroll_request_when_scroll_is_pending_waits_for_render_ack() -> rootcause::Result<()> {
        let (input_sender, mut input_receiver) = tokio::sync::mpsc::channel(2);

        let mut renderer = ClientRenderer::with_synchronized_output(
            layout_snapshot()?,
            pane_regions_snapshot()?,
            SynchronizedOutput::Csi,
        );

        renderer.apply_render_logical(muxr_core::RenderUpdate::Baseline(render_baseline()?))?;
        renderer.apply_selection_input_logical(SelectionInput::Start(ClientMousePosition { row: 0, col: 0 }))?;

        let initial = renderer
            .set_selection_edge_drag(ClientMousePosition { row: 2, col: 1 }, None)
            .ok_or_else(|| report!("Expected initial muxr edge scroll request"))?;

        let expected = ClientRequest::ScrollPaneLineAt {
            direction: PaneScrollDirection::Down,
            position: ClientMousePosition { row: 0, col: 1 },
        };

        assert_that!(
            copy_selection_test_helpers::edge_scroll_request(&initial),
            eq(&expected)
        );
        assert_that!(
            send_edge_scroll_request(&input_sender, &mut renderer, initial),
            eq(ClientInputSend::Accepted)
        );
        assert_that!(input_receiver.blocking_recv(), eq(Some(expected.clone())));
        assert_that!(
            send_selection_edge_scroll_request(&input_sender, &mut renderer),
            eq(ClientInputSend::Accepted)
        );
        assert_that!(
            input_receiver.try_recv(),
            err(matches_pattern!(tokio::sync::mpsc::error::TryRecvError::Empty))
        );

        renderer.apply_pane_regions_logical(pane_regions_snapshot_with_visible_top_row(1)?);
        renderer.apply_render_logical(muxr_core::RenderUpdate::Baseline(render_baseline()?))?;
        let flushed = renderer.presentation_snapshot();
        renderer.acknowledge_presentation(&flushed);

        assert_that!(
            send_selection_edge_scroll_request(&input_sender, &mut renderer),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(input_receiver.try_recv(), eq(Ok(expected)));

        Ok(())
    }

    #[test]
    fn test_send_edge_scroll_request_when_queue_is_full_does_not_mark_scroll_pending() -> rootcause::Result<()> {
        let (input_sender, mut input_receiver) = tokio::sync::mpsc::channel(1);

        assert_that!(input_sender.try_send(ClientRequest::Pong), ok(eq(())));

        let mut renderer = ClientRenderer::with_synchronized_output(
            layout_snapshot()?,
            pane_regions_snapshot()?,
            SynchronizedOutput::Csi,
        );

        renderer.apply_render_logical(muxr_core::RenderUpdate::Baseline(render_baseline()?))?;
        renderer.apply_selection_input_logical(SelectionInput::Start(ClientMousePosition { row: 0, col: 0 }))?;

        let request = renderer
            .set_selection_edge_drag(ClientMousePosition { row: 2, col: 1 }, None)
            .ok_or_else(|| report!("Expected muxr edge scroll request"))?;

        assert_that!(
            send_edge_scroll_request(&input_sender, &mut renderer, request),
            eq(ClientInputSend::Accepted)
        );
        assert_that!(input_receiver.try_recv(), eq(Ok(ClientRequest::Pong)));
        assert_that!(
            send_selection_edge_scroll_request(&input_sender, &mut renderer),
            eq(ClientInputSend::Accepted)
        );

        assert_that!(
            input_receiver.blocking_recv(),
            eq(Some(ClientRequest::ScrollPaneLineAt {
                direction: PaneScrollDirection::Down,
                position: ClientMousePosition { row: 0, col: 1 },
            }))
        );

        Ok(())
    }

    #[rstest::rstest]
    #[case(ClientInputAction::ClearSelection)]
    #[case(ClientInputAction::CopySelection)]
    #[case(ClientInputAction::CopySelectionInline)]
    #[case(ClientInputAction::Mouse(sidebar_event(0)))]
    #[case(ClientInputAction::Mouse(sidebar_event(64)))]
    #[case(ClientInputAction::Mouse(sidebar_event(32)))]
    #[case(ClientInputAction::Mouse(ClientMouseEvent{phase:ClientMouseEventPhase::Release,..sidebar_event(0)}))]
    fn test_input_when_hovering_suppresses_until_reentry(
        #[case] action: ClientInputAction,
        #[values(false, true)] visible: bool,
    ) -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let config = MuxrConfig::new()?;
            let (sender, mut receiver) = tokio::sync::mpsc::channel(4);

            let mut renderer = ClientRenderer::with_synchronized_output(
                layout_snapshot()?,
                pane_regions_snapshot()?,
                SynchronizedOutput::Csi,
            );

            let motion = ClientInputAction::Mouse(sidebar_event(35));
            handle_client_input_action(motion.clone(), &config, &sender, &mut renderer).await?;

            if visible {
                expire_hover(&mut renderer)?;
            }

            let click = action == ClientInputAction::Mouse(sidebar_event(0));

            let result = handle_client_input_action(action, &config, &sender, &mut renderer).await?;
            handle_client_input_action(motion.clone(), &config, &sender, &mut renderer).await?;

            assert_that!(result, eq(ClientInputSend::Accepted));
            assert_that!(
                matches!(renderer.hover, crate::tab_bar::tooltip::Hover::Suppressed(_)),
                eq(true)
            );

            if click {
                assert_that!(receiver.try_recv(), ok(eq(ClientRequest::FocusTab(TabId::new(1)?))));
            }

            assert_that!(receiver.is_empty(), eq(true));

            let outside = ClientInputAction::Mouse(ClientMouseEvent {
                position: ClientMousePosition { col: 22, row: 0 },
                ..sidebar_event(35)
            });

            handle_client_input_action(outside, &config, &sender, &mut renderer).await?;
            handle_client_input_action(motion, &config, &sender, &mut renderer).await?;

            assert_that!(renderer.hover.deadline().is_some(), eq(true));
            assert_that!(receiver.is_empty(), eq(true));

            Ok(())
        })
    }

    #[test]
    fn test_encode_presentation_when_renderer_advances_draws_captured_frame() -> rootcause::Result<()> {
        let mut renderer = ClientRenderer::with_synchronized_output(
            layout_snapshot()?,
            pane_regions_snapshot()?,
            SynchronizedOutput::Csi,
        );

        renderer.apply_render_logical(tooltip_frame(1, "captured")?)?;
        let snapshot = renderer.presentation_snapshot();
        renderer.apply_sidebar_layout_logical(tooltip_layout("later title")?);
        renderer.apply_render_logical(tooltip_frame(2, "newer")?)?;

        let bytes = renderer
            .encode_presentation(None, &snapshot)?
            .ok_or_else(|| report!("Missing captured presentation"))?;

        let output = String::from_utf8(bytes)?;

        assert_that!(output, contains_substring("captured"));
        assert_that!(output, contains_substring("cx Fix login"));
        assert_that!(output, not(contains_substring("newer")));
        assert_that!(output, not(contains_substring("later title")));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_dismissed_restores_selected_cells_and_cursor() -> rootcause::Result<()> {
        let regions = PaneRegionsSnapshot::new(vec![muxr_core::PaneRegionSnapshot::new(
            PaneId::new(1)?,
            0,
            0,
            40,
            8,
            muxr_core::PaneMouseMode::None,
            0,
        )?])?;

        let mut renderer =
            ClientRenderer::with_synchronized_output(layout_snapshot()?, regions, SynchronizedOutput::Csi);

        renderer.resize(TerminalSize::new(61, 8)?);
        renderer.apply_render_logical(tooltip_frame(1, "selected")?)?;
        renderer.apply_selection_input_logical(SelectionInput::Start(ClientMousePosition { row: 2, col: 0 }))?;
        renderer.apply_selection_input_logical(SelectionInput::End(ClientMousePosition { row: 2, col: 7 }))?;
        let selected = renderer.presentation_snapshot();

        show_tooltip(&mut renderer)?;
        let covered = renderer.presentation_snapshot();

        renderer.hover.dismiss();
        let restored = renderer.presentation_snapshot();

        let transaction = renderer
            .encode_presentation(Some(&covered), &restored)?
            .ok_or_else(|| report!("Missing restoration"))?;

        assert_that!(restored, eq(selected));
        assert_that!(String::from_utf8(transaction)?, contains_substring("\x1b[48;5;238m"));

        Ok(())
    }

    #[test]
    fn test_render_coordinator_when_tooltip_resizes_waits_for_matching_frame() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        let mut coordinator = RenderCoordinator::new();
        let output = RecordingRenderSink::default();
        show_tooltip(&mut renderer)?;
        coordinator.submit(&mut renderer, &output)?;

        renderer.resize(TerminalSize::new(51, 8)?);
        coordinator.complete(&mut renderer, &output)?;
        renderer.apply_render_logical(tooltip_frame(2, "stale")?)?;
        coordinator.submit(&mut renderer, &output)?;

        assert_that!(output.len(), eq(1));

        renderer.apply_render_logical(tooltip_frame_with_width(3, "resized", 30)?)?;
        coordinator.submit(&mut renderer, &output)?;
        let resized = String::from_utf8(output.transaction(1)?)?;

        assert_that!(resized, contains_substring("resized"));
        assert_that!(resized, not(contains_substring("╭")));

        Ok(())
    }

    #[test]
    fn test_render_coordinator_when_narrow_resize_keeps_pane_size_dismisses_immediately() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        renderer.resize(TerminalSize::new(20, 8)?);
        renderer.apply_render_logical(tooltip_frame_with_width(2, "x", 1)?)?;
        show_tooltip(&mut renderer)?;
        let mut coordinator = RenderCoordinator::new();
        let output = RecordingRenderSink::default();
        coordinator.submit(&mut renderer, &output)?;
        coordinator.complete(&mut renderer, &output)?;

        renderer.resize(TerminalSize::new(19, 8)?);
        coordinator.submit(&mut renderer, &output)?;
        let restored = String::from_utf8(output.transaction(1)?)?;

        assert_that!(restored, contains_substring("▎"));
        assert_that!(restored, not(contains_substring("╭")));

        Ok(())
    }

    #[test]
    fn test_capture_when_shell_has_sidebar_enables_motion() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        let initial = renderer.presentation_snapshot();

        let bytes = renderer
            .encode_presentation(None, &initial)?
            .ok_or_else(|| report!("Missing initial frame"))?;

        assert_that!(String::from_utf8(bytes)?, starts_with("\x1b[?1003h"));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_agent_is_idle_draws_plain_command_and_sidebar_colors() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        let initial = renderer.presentation_snapshot();

        show_tooltip(&mut renderer)?;

        let bytes = renderer
            .encode_presentation(Some(&initial), &renderer.presentation_snapshot())?
            .ok_or_else(|| report!("Missing tooltip"))?;

        let output = String::from_utf8(bytes)?;

        assert_that!(output, contains_substring("cx Fix login"));
        assert_that!(output, not(contains_substring("•")));
        assert_that!(output, contains_substring("\x1b[48;2;0;19;0m\x1b[38;2;50;50;50m"));
        assert_that!(output, contains_substring("│ \x1b[38;5;15m/tmp"));
        assert_that!(output, ends_with("\x1b[0m\x1b8\x1b[?2026l"));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_sidebar_changes_in_flight_presents_latest_pane() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        let mut coordinator = RenderCoordinator::new();
        let output = RecordingRenderSink::default();
        coordinator.submit(&mut renderer, &output)?;
        coordinator.complete(&mut renderer, &output)?;
        show_tooltip(&mut renderer)?;
        coordinator.submit(&mut renderer, &output)?;

        renderer.apply_sidebar_layout_logical(tooltip_layout("intermediate")?);
        coordinator.submit(&mut renderer, &output)?;
        renderer.apply_sidebar_layout_logical(tooltip_layout("Review changes across several worktrees")?);
        coordinator.complete(&mut renderer, &output)?;
        let updated = String::from_utf8(output.transaction(2)?)?;

        assert_that!(output.len(), eq(3));
        assert_that!(updated, contains_substring("/development/worktrees/other"));
        assert_that!(
            updated,
            contains_substring(
                "│ \x1b[1m\x1b[38;2;255;0;0m•\x1b[22m\x1b[38;5;15m cl Review changes across several worktrees"
            )
        );
        assert_that!(updated, not(contains_substring("intermediate")));

        renderer.apply_sidebar_layout_logical(tooltip_layout("")?);
        coordinator.complete(&mut renderer, &output)?;
        coordinator.complete(&mut renderer, &output)?;
        let cleared = String::from_utf8(output.transaction(3)?)?;

        assert_that!(cleared, not(contains_substring("Review")));
        assert_that!(cleared, contains_substring("before"));
        assert_that!(output.len(), eq(4));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_pane_streams_draws_above_latest_frame() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        show_tooltip(&mut renderer)?;
        let covered = renderer.presentation_snapshot();

        renderer.apply_render_logical(tooltip_frame(2, "latest")?)?;

        let bytes = renderer
            .encode_presentation(Some(&covered), &renderer.presentation_snapshot())?
            .ok_or_else(|| report!("Missing stream update"))?;

        let output = String::from_utf8(bytes)?;

        let (pane, overlay) = output.split_once('╭').ok_or_else(|| report!("Missing overlay"))?;

        assert_that!(pane, contains_substring("latest"));
        assert_that!(overlay, contains_substring("cx Fix login"));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_dismissed_after_streaming_restores_latest_rows() -> rootcause::Result<()> {
        let mut renderer = tooltip_renderer()?;
        show_tooltip(&mut renderer)?;
        renderer.apply_render_logical(tooltip_frame(2, "latest")?)?;
        let covered = renderer.presentation_snapshot();

        renderer.hover.dismiss();

        let bytes = renderer
            .encode_presentation(Some(&covered), &renderer.presentation_snapshot())?
            .ok_or_else(|| report!("Missing restored rows"))?;

        let restored = String::from_utf8(bytes)?;

        assert_that!(restored, contains_substring("latest"));
        assert_that!(restored, contains_substring("▎"));
        assert_that!(restored, not(contains_substring("╭")));
        assert_that!(restored, ends_with("\x1b[1;23H\x1b[?25h\x1b[?2026l"));

        Ok(())
    }

    fn tooltip_renderer() -> rootcause::Result<ClientRenderer> {
        let mut renderer = ClientRenderer::with_synchronized_output(
            layout_snapshot()?,
            pane_regions_snapshot()?,
            SynchronizedOutput::Csi,
        );

        renderer.resize(TerminalSize::new(61, 8)?);
        renderer.sync_mouse_capture_logical();
        renderer.apply_render_logical(tooltip_frame(1, "before")?)?;

        Ok(renderer)
    }

    fn show_tooltip(renderer: &mut ClientRenderer) -> rootcause::Result<()> {
        renderer
            .hover
            .observe(sidebar_event(35), Some(TabId::new(1)?), time::Instant::now());

        expire_hover(renderer)
    }

    fn session_paths(base: &Path, raw: &str) -> rootcause::Result<(SessionName, SessionPaths)> {
        let session = raw.parse()?;
        let root = base.join("sessions").join(raw);

        Ok((
            session,
            SessionPaths {
                socket: root.join("server.sock"),
                pid: root.join("server.pid"),
                layout: root.join("layout.json"),
                panes: root.join("panes"),
                root,
            },
        ))
    }

    const fn sidebar_event(button: u16) -> ClientMouseEvent {
        ClientMouseEvent {
            button,
            phase: ClientMouseEventPhase::Press,
            position: ClientMousePosition { col: 18, row: 0 },
        }
    }

    fn expire_hover(renderer: &mut ClientRenderer) -> rootcause::Result<()> {
        let deadline = renderer
            .hover
            .deadline()
            .ok_or_else(|| report!("Expected pending tooltip"))?;

        renderer.hover.expire(deadline);

        Ok(())
    }

    fn tooltip_layout(title: &str) -> rootcause::Result<LayoutSnapshot> {
        let layout = layout_snapshot()?;
        let tab = layout.tabs().first().ok_or_else(|| report!("Missing test tab"))?;
        let mut panes = tab.panes().to_vec();

        panes.push(PaneSnapshot {
            id: PaneId::new(2)?,
            cwd: "/development/worktrees/other".to_owned(),
            cmd_label: Some("cl".to_owned()),
            title: title.to_owned(),
            focus_seq: 2,
            tracked_process_state: muxr_core::TrackedProcessState::Unseen,
        });

        LayoutSnapshot::new(
            *tab.id(),
            vec![TabSnapshot::new(*tab.id(), "default", *tab.active_pane(), panes)?],
        )
    }

    fn tooltip_frame(seq: u64, text: &str) -> rootcause::Result<RenderUpdate> {
        tooltip_frame_with_width(seq, text, 40)
    }

    fn tooltip_frame_with_width(seq: u64, text: &str, width: u16) -> rootcause::Result<RenderUpdate> {
        let rows = (0..8)
            .map(|row| {
                let mut cells = text.chars().map(|c| render_cell(&c.to_string())).collect::<Vec<_>>();
                cells.resize(usize::from(width), render_cell(" "));

                muxr_core::RenderRowSpan::new(row, 0, cells)
            })
            .collect::<rootcause::Result<Vec<_>>>()?;

        let cursor = muxr_core::RenderCursor {
            row: 0,
            col: width.saturating_sub(1).min(1),
            shape: muxr_core::RenderCursorShape::Default,
            visibility: muxr_core::RenderCursorVisibility::Visible,
        };

        Ok(RenderUpdate::Baseline(muxr_core::RenderBaseline::new(
            seq,
            TerminalSize::new(width, 8)?,
            cursor,
            rows,
        )?))
    }

    fn layout_snapshot() -> rootcause::Result<LayoutSnapshot> {
        let active_tab = TabId::new(1)?;
        let active_pane = PaneId::new(1)?;

        let pane = PaneSnapshot {
            tracked_process_state: muxr_core::TrackedProcessState::Seen,
            cwd: "/tmp".to_owned(),
            cmd_label: Some("cx".to_owned()),
            focus_seq: 1,
            id: active_pane,
            title: "Fix login".to_owned(),
        };

        let tab = TabSnapshot::new(active_tab, "default", active_pane, vec![pane])?;

        LayoutSnapshot::new(active_tab, vec![tab])
    }

    fn pane_regions_snapshot() -> rootcause::Result<PaneRegionsSnapshot> {
        pane_regions_snapshot_with_visible_top_row(0)
    }

    fn pane_regions_snapshot_with_visible_top_row(visible_top_row: u64) -> rootcause::Result<PaneRegionsSnapshot> {
        PaneRegionsSnapshot::new(vec![muxr_core::PaneRegionSnapshot::new(
            muxr_core::PaneId::new(1)?,
            0,
            0,
            2,
            1,
            muxr_core::PaneMouseMode::None,
            visible_top_row,
        )?])
    }

    fn render_baseline() -> rootcause::Result<muxr_core::RenderBaseline> {
        muxr_core::RenderBaseline::new(
            1,
            TerminalSize::new(2, 1)?,
            muxr_core::RenderCursor {
                row: 0,
                col: 1,
                shape: muxr_core::RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![muxr_core::RenderRowSpan::new(
                0,
                0,
                vec![render_cell("a"), render_cell("b")],
            )?],
        )
    }

    fn render_cell(text: &str) -> muxr_core::RenderCell {
        muxr_core::RenderCell::narrow(text, muxr_core::RenderStyle::default())
    }

    fn runtime() -> rootcause::Result<tokio::runtime::Runtime> {
        Ok(tokio::runtime::Runtime::new().context("failed to build muxr client test runtime")?)
    }
}

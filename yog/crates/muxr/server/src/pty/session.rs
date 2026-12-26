use std::io::Read;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
#[cfg(test)]
use std::time::Duration;

use kanal::SendError;
use kanal::Sender;
use muxr_config::ScrollbackConfig;
use muxr_config::ScrollbackDumpStyle;
use muxr_core::ClientMouseEvent;
use muxr_core::PaneMouseMode;
use muxr_core::PaneRegionSnapshot;
use muxr_core::PaneScrollDirection;
use muxr_core::RowWrap;
use muxr_core::TerminalSize;
#[cfg(test)]
use parking_lot::Condvar;
use parking_lot::Mutex;
use portable_pty::Child;
use portable_pty::ChildKiller;
use portable_pty::MasterPty;
use portable_pty::PtySize;
use rootcause::prelude::ResultExt;
use rootcause::report;
use thread::JoinHandle;
use tokio::sync::Notify;
use tracing::dispatcher;

use crate::pty::cmd::ShellCmd;
use crate::pty::event::PtyEvent;
use crate::pty::event::PtyExitStatus;
use crate::pty::writer;
use crate::pty::writer::PtyWriter;
use crate::render_state::OutputFreshness;
use crate::session::tracing::pty;
use crate::terminal::AgentSignal;
use crate::terminal::TerminalApplicationMode;
use crate::terminal::TerminalCursorKeyMode;
use crate::terminal::TerminalFocusEvent;
use crate::terminal::TerminalMouseProtocol;
use crate::terminal::TerminalReplies;
use crate::terminal::TerminalScrollMove;
use crate::terminal::TerminalSnapshot;
use crate::terminal::TerminalSnapshotScope;
use crate::terminal::TerminalState;

const READ_BUFFER_SIZE: usize = 8192;

type PtyChild = Box<dyn Child + Send + Sync>;
type SharedPtyChild = Arc<Mutex<Option<PtyChild>>>;

pub struct PtySession {
    child_wait_handle: Option<JoinHandle<()>>,
    handle: PtyHandle,
    reader_handle: Option<JoinHandle<()>>,
    writer_handle: Option<JoinHandle<()>>,
}

impl PtySession {
    pub fn spawn(
        cmd: &ShellCmd,
        cwd: &str,
        size: &TerminalSize,
        scrollback: ScrollbackConfig,
        pane_exit_notify: Arc<Notify>,
    ) -> rootcause::Result<Self> {
        let state = Arc::new(PtyState::new(size, scrollback, pane_exit_notify));

        let pty_pair = portable_pty::native_pty_system()
            .openpty(pty_size(size))
            .map_err(|error| report!("Failed to open muxr shell pty").attach(format!("error={error:#}")))?;

        let mut child = pty_pair
            .slave
            .spawn_command(cmd.cmd_builder(cwd)?)
            .map_err(|error| report!("Failed to spawn muxr shell process").attach(format!("error={error:#}")))?;

        let child_process_id = child.process_id();
        let child_killer = Arc::new(Mutex::new(child.clone_killer()));

        let reader = pty_pair
            .master
            .try_clone_reader()
            .map_err(|error| report!("Failed to clone muxr pty reader").attach(format!("error={error:#}")))?;

        let writer = pty_pair
            .master
            .take_writer()
            .map_err(|error| report!("Failed to take muxr pty writer").attach(format!("error={error:#}")))?;

        drop(pty_pair.slave);

        let (writer, writer_handle) = match writer::spawn(writer) {
            Ok(writer_parts) => writer_parts,
            Err(error) => {
                kill_and_wait_child(child.as_mut());

                return Err(error);
            }
        };

        let handle = PtyHandle {
            child_killer,
            child_process_id,
            master: Arc::new(Mutex::new(pty_pair.master)),
            state: Arc::clone(&state),
            writer: writer.clone(),
        };

        let mut session = Self {
            child_wait_handle: None,
            handle,
            reader_handle: None,
            writer_handle: Some(writer_handle),
        };

        // Own started resources before each later fallible thread spawn so normal drop cleanup runs on those error
        // paths.
        session.child_wait_handle = Some(spawn_child_wait_thread(child, &state)?);
        session.reader_handle = Some(spawn_reader_thread(reader, state, writer)?);

        Ok(session)
    }

    pub fn handle(&self) -> PtyHandle {
        self.handle.clone()
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if !self.handle.state.exited.load(Ordering::Acquire) {
            kill_child(&self.handle.child_killer);
        }

        if let Some(child_wait_handle) = self.child_wait_handle.take()
            && child_wait_handle.join().is_err()
        {
            pty::shutdown_failed("join_child_wait", "child wait thread panicked");
        }

        let writer_shutdown = self
            .handle
            .writer
            .shutdown()
            .inspect_err(|error| {
                pty::shutdown_failed("queue_writer_shutdown", error);
            })
            .is_ok();

        if let Some(reader_handle) = self.reader_handle.take()
            && reader_handle.join().is_err()
        {
            pty::shutdown_failed("join_reader", "reader thread panicked");
        }

        if writer_shutdown
            && let Some(writer_handle) = self.writer_handle.take()
            && writer_handle.join().is_err()
        {
            pty::shutdown_failed("join_writer", "writer thread panicked");
        }
    }
}

#[derive(Clone)]
pub struct PtyHandle {
    child_killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    child_process_id: Option<u32>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    state: Arc<PtyState>,
    writer: PtyWriter,
}

impl PtyHandle {
    #[cfg(test)]
    pub fn attach_sink(&self, sender: Sender<PtyEvent>) -> PtySinkGuard {
        self.attach_sink_with_output_wakeup(sender, Arc::new(AtomicBool::new(false)))
    }

    /// Attach this pane to an output bridge sharing one session-level wakeup gate.
    ///
    /// The attached-session consumer sweeps every pane after one `OutputReady`, so separate per-pane markers only
    /// create redundant bounded-channel traffic during a noisy output burst.
    #[cfg(test)]
    pub fn attach_sink_with_output_wakeup(
        &self,
        sender: Sender<PtyEvent>,
        output_wakeup_pending: Arc<AtomicBool>,
    ) -> PtySinkGuard {
        self.state.attach_sink_with_output_wakeup(sender, output_wakeup_pending)
    }

    pub fn exit_state(&self) -> PtyExitState {
        if self.state.exited.load(Ordering::Acquire) {
            PtyExitState::Exited
        } else {
            PtyExitState::Running
        }
    }

    pub fn resize(&self, size: &TerminalSize) -> rootcause::Result<()> {
        self.master
            .lock()
            .resize(pty_size(size))
            .map_err(|error| report!("Failed to resize muxr shell pty").attach(format!("error={error:#}")))?;

        let mut terminal = self.state.terminal.lock();
        terminal.resize(size);
        drop(terminal);

        Ok(())
    }

    pub fn write_input(&self, bytes: &[u8]) -> rootcause::Result<PtyViewportMove> {
        if bytes.is_empty() {
            return Ok(PtyViewportMove::Unchanged);
        }

        // PTY-bound input should reveal the live viewport before an app echoes typed bytes; some apps do not echo, so
        // callers need the changed flag to redraw immediately after resetting scrollback.
        let viewport_move = PtyViewportMove::from(self.state.terminal.lock().scroll_to_bottom());

        self.writer.write_bytes(
            bytes,
            "failed to write client input to muxr shell pty",
            "failed to flush muxr shell pty input",
        )?;

        Ok(viewport_move)
    }

    pub fn write_paste(&self, bytes: &[u8]) -> rootcause::Result<PtyViewportMove> {
        if bytes.is_empty() {
            return Ok(PtyViewportMove::Unchanged);
        }

        let (viewport_move, paste_mode) = {
            let mut terminal = self.state.terminal.lock();
            let viewport_move = PtyViewportMove::from(terminal.scroll_to_bottom());

            (viewport_move, terminal.paste_mode())
        };

        let framed = crate::terminal::paste_input_bytes(bytes, paste_mode);

        self.writer.write_bytes(
            &framed,
            "failed to write client paste to muxr shell pty",
            "failed to flush muxr shell pty paste",
        )?;

        Ok(viewport_move)
    }

    pub fn write_mouse_event(
        &self,
        event: ClientMouseEvent,
        region: &PaneRegionSnapshot,
        protocol: TerminalMouseProtocol,
    ) -> rootcause::Result<PtyMouseWrite> {
        let Some(bytes) = crate::pane::mouse::encode_pty_mouse_event(event, region, protocol)? else {
            return Ok(PtyMouseWrite::Ignored);
        };

        // Scrollback follows only events that reach the PTY, so filtered motion does not hide history.
        let viewport_move = PtyViewportMove::from(self.state.terminal.lock().scroll_to_bottom());

        self.writer.write_bytes(
            &bytes,
            "failed to write client mouse event to muxr shell pty",
            "failed to flush muxr shell pty mouse event",
        )?;

        Ok(PtyMouseWrite::Sent(viewport_move))
    }

    pub fn write_faux_scroll_input(
        &self,
        direction: PaneScrollDirection,
        cursor_key_mode: TerminalCursorKeyMode,
    ) -> rootcause::Result<PtyViewportMove> {
        self.write_input(&crate::pane::scroll::faux_scroll_input_bytes(
            direction,
            cursor_key_mode,
        ))
    }

    pub fn write_focus_event(&self, event: TerminalFocusEvent) -> rootcause::Result<()> {
        let focus_reporting = self.application_mode().focus_reporting;

        self.writer.write_focus_event(focus_reporting, event)
    }

    pub fn mouse_mode(&self) -> PaneMouseMode {
        self.application_mode().pane_mouse_mode()
    }

    pub fn application_mode(&self) -> TerminalApplicationMode {
        self.state.terminal.lock().application_mode()
    }

    pub fn scroll(&self, direction: PaneScrollDirection) -> TerminalScrollMove {
        self.state.terminal.lock().scroll(direction)
    }

    pub fn scroll_one_line(&self, direction: PaneScrollDirection) -> TerminalScrollMove {
        self.state.terminal.lock().scroll_one_line(direction)
    }

    pub fn visible_top_row(&self) -> rootcause::Result<u64> {
        self.state.terminal.lock().visible_top_row()
    }

    pub fn visible_row_wraps(&self) -> Vec<RowWrap> {
        self.state.terminal.lock().visible_row_wraps()
    }

    pub fn exit_status(&self) -> Option<PtyExitStatus> {
        self.state.exit_status.lock().clone()
    }

    pub const fn process_id(&self) -> Option<u32> {
        self.child_process_id
    }

    pub fn fg_process_group(&self) -> Option<u32> {
        self.master
            .lock()
            .process_group_leader()
            .and_then(|process_group| u32::try_from(process_group).ok())
            .filter(|process_group| *process_group != 0)
    }

    pub fn terminal_title(&self) -> Option<String> {
        self.state.terminal.lock().title()
    }

    pub fn take_title_changes(&self) -> Vec<Option<String>> {
        self.state.take_title_changes()
    }

    pub fn take_screen_dirty(&self) -> PtyScreenDmg {
        self.state.take_screen_dirty()
    }

    /// Acknowledge an attached client's output turn before it consumes sticky output state.
    pub fn acknowledge_output_wakeup(&self) {
        self.state.acknowledge_output_wakeup();
    }

    /// Retry a sticky output wakeup after another PTY event made capacity available.
    pub fn retry_output_wakeup(&self) -> rootcause::Result<()> {
        self.state.retry_output_wakeup()
    }

    #[cfg(test)]
    pub fn output_generation(&self) -> u64 {
        *self.state.output_waiter.0.lock()
    }

    #[cfg(test)]
    pub fn wait_for_output(&self, previous_generation: u64, timeout: Duration) {
        let mut generation = self.state.output_waiter.0.lock();

        if *generation <= previous_generation {
            let _ = self.state.output_waiter.1.wait_for(&mut generation, timeout);
        }
    }

    pub fn pane_render_snapshot(&self, scope: TerminalSnapshotScope) -> rootcause::Result<PtyRenderSnapshot> {
        let mut terminal = self.state.terminal.lock();

        Ok(PtyRenderSnapshot {
            terminal: terminal.render_snapshot(scope)?,
        })
    }

    /// Read only the viewport data needed for a `PaneRegions` event.
    ///
    /// This deliberately avoids cloning terminal cells; the render composer requests those only for panes that are
    /// actually damaged.
    pub fn pane_render_metadata(&self) -> rootcause::Result<PtyRenderMetadata> {
        let terminal = self.state.terminal.lock();

        Ok(PtyRenderMetadata {
            mouse_mode: terminal.application_mode().pane_mouse_mode(),
            visible_top_row: terminal.visible_top_row()?,
            visible_row_wraps: terminal.visible_row_wraps(),
        })
    }

    pub fn write_scrollback_dump(&self, style: ScrollbackDumpStyle, writer: &mut impl Write) -> rootcause::Result<()> {
        let dump = self.state.terminal.lock().scrollback_dump(style);

        Ok(writer
            .write_all(&dump)
            .context("failed to write muxr scrollback dump")?)
    }

    pub(crate) fn attach_observer(
        &self,
        sender: Sender<PtyEvent>,
        gate: Arc<AtomicBool>,
        observer: AgentObserver,
    ) -> PtySinkGuard {
        self.state.install_sink(sender, gate, Some(observer))
    }

    pub(crate) fn foreground_reader(&self) -> impl Fn() -> (Option<u32>, Option<u32>) + use<> {
        // Capture just the process source. A handle here would keep its own sink alive.
        let master = Arc::clone(&self.master);
        let shell = self.child_process_id;

        move || {
            let group = master
                .lock()
                .process_group_leader()
                .and_then(|id| u32::try_from(id).ok())
                .filter(|id| *id != 0);

            (group, shell)
        }
    }

    #[cfg(test)]
    pub(crate) fn inject_output(&self, bytes: &[u8]) -> rootcause::Result<()> {
        let _replies = self.state.append_output(bytes)?;

        Ok(())
    }

    pub(crate) fn take_status_dirty(&self) -> bool {
        self.state.status_dirty.swap(false, Ordering::AcqRel)
    }
}

/// Pane render data captured under one terminal-state lock.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PtyRenderMetadata {
    mouse_mode: PaneMouseMode,
    visible_row_wraps: Vec<RowWrap>,
    visible_top_row: u64,
}

impl PtyRenderMetadata {
    pub const fn mouse_mode(&self) -> PaneMouseMode {
        self.mouse_mode
    }

    pub fn visible_row_wraps(&self) -> &[RowWrap] {
        &self.visible_row_wraps
    }

    pub const fn visible_top_row(&self) -> u64 {
        self.visible_top_row
    }
}

/// Pane render data captured under one terminal-state lock.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PtyRenderSnapshot {
    terminal: TerminalSnapshot,
}

impl PtyRenderSnapshot {
    pub const fn terminal(&self) -> &TerminalSnapshot {
        &self.terminal
    }

    pub fn apply_update(&mut self, update: Self) -> rootcause::Result<Vec<u16>> {
        self.terminal.apply_update(update.terminal)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PtyViewportMove {
    MovedToBottom,
    #[default]
    Unchanged,
}

impl From<TerminalScrollMove> for PtyViewportMove {
    fn from(value: TerminalScrollMove) -> Self {
        match value {
            TerminalScrollMove::Moved => Self::MovedToBottom,
            TerminalScrollMove::Unchanged => Self::Unchanged,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PtyMouseWrite {
    Ignored,
    Sent(PtyViewportMove),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PtyScreenDmg {
    Dirty,
    #[default]
    Clean,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PtyExitState {
    Exited,
    Running,
}

pub struct PtySinkGuard {
    output_current: Arc<AtomicBool>,
    state: Arc<PtyState>,
}

impl PtySinkGuard {
    /// Return current while full `OutputReady` events are coalesced, and stale after the live sink disconnects.
    pub fn output_freshness(&self) -> OutputFreshness {
        if self.output_current.load(Ordering::Acquire) {
            OutputFreshness::Current
        } else {
            OutputFreshness::Stale
        }
    }
}

impl Drop for PtySinkGuard {
    fn drop(&mut self) {
        let mut active = self.state.active_sink.lock();

        if active
            .as_ref()
            .is_some_and(|sink| Arc::ptr_eq(&sink.output_current, &self.output_current))
        {
            *active = None;
        }
    }
}

// Only a fragmented frame needs an identity stamp across reads. The sink itself
// identifies the attachment, and the revision detects an observed switch back.
pub struct AgentObserver {
    pub apply: Box<dyn Fn(Vec<AgentSignal>) -> bool + Send + Sync>,
    pub stamp: Box<dyn Fn() -> Option<(u32, u64)> + Send + Sync>,
    pub pending: Option<(u32, u64)>,
}

struct ActivePtySink {
    observer: Option<AgentObserver>,
    output_current: Arc<AtomicBool>,
    output_wakeup_pending: Arc<AtomicBool>,
    sender: Sender<PtyEvent>,
}

struct PtyState {
    active_sink: Mutex<Option<ActivePtySink>>,
    exited: AtomicBool,
    exit_status: Mutex<Option<PtyExitStatus>>,
    pane_exit_notify: Arc<Notify>,
    #[cfg(test)]
    output_waiter: (Mutex<u64>, Condvar),
    status_dirty: AtomicBool,
    screen_dirty: AtomicBool,
    terminal: Mutex<TerminalState>,
    title_changes: Mutex<Vec<Option<String>>>,
}

impl PtyState {
    fn new(size: &TerminalSize, scrollback: ScrollbackConfig, pane_exit_notify: Arc<Notify>) -> Self {
        Self {
            active_sink: Mutex::new(None),
            exited: AtomicBool::new(false),
            exit_status: Mutex::new(None),
            pane_exit_notify,
            #[cfg(test)]
            output_waiter: (Mutex::new(0), Condvar::new()),
            status_dirty: AtomicBool::new(false),
            screen_dirty: AtomicBool::new(false),
            terminal: Mutex::new(TerminalState::with_scrollback(size, scrollback)),
            title_changes: Mutex::new(Vec::new()),
        }
    }

    #[cfg(test)]
    fn attach_sink(self: &Arc<Self>, sender: Sender<PtyEvent>) -> PtySinkGuard {
        self.attach_sink_with_output_wakeup(sender, Arc::new(AtomicBool::new(false)))
    }

    #[cfg(test)]
    fn attach_sink_with_output_wakeup(
        self: &Arc<Self>,
        sender: Sender<PtyEvent>,
        output_wakeup_pending: Arc<AtomicBool>,
    ) -> PtySinkGuard {
        self.install_sink(sender, output_wakeup_pending, None)
    }

    fn install_sink(
        self: &Arc<Self>,
        sender: Sender<PtyEvent>,
        output_wakeup_pending: Arc<AtomicBool>,
        observer: Option<AgentObserver>,
    ) -> PtySinkGuard {
        let output_current = Arc::new(AtomicBool::new(true));
        // Attach and parsing both acquire terminal before sink. An OSC opened
        // under the previous attachment must not publish into the new one.
        let mut terminal = self.terminal.lock();
        terminal.attachment_changed();
        let mut active = self.active_sink.lock();
        self.title_changes.lock().clear();
        self.screen_dirty.store(false, Ordering::Release);
        self.status_dirty.store(false, Ordering::Release);

        *active = Some(ActivePtySink {
            observer,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending,
            sender,
        });

        drop(active);
        drop(terminal);

        PtySinkGuard {
            output_current,
            state: Arc::clone(self),
        }
    }

    fn append_output(&self, bytes: &[u8]) -> rootcause::Result<TerminalReplies> {
        let (mut active_sink, terminal_replies) = {
            let mut terminal = self.terminal.lock();
            let mut active_sink = self.active_sink.lock();
            let observer = active_sink.as_mut().and_then(|sink| sink.observer.as_mut());

            if terminal.pending_osc()
                && let Some(reader) = observer.as_ref()
                && (reader.pending.is_none() || reader.pending != (reader.stamp)())
            {
                terminal.attachment_changed();
            }

            let process_outcome = terminal.process(bytes);
            let pending = terminal.pending_osc();

            if process_outcome.screen_dmg() == crate::terminal::TerminalScreenDmg::Dirty {
                // Output events are coalesced, so the visible-screen dirty bit must be sticky until the server consumes
                // it.
                self.screen_dirty.store(true, Ordering::Release);
            }

            let terminal_replies = process_outcome.into_replies();
            let title_changes = terminal.take_title_changes();
            let signals = terminal.take_agent_signals();
            drop(terminal);

            if let Some(reader) = observer {
                if !signals.is_empty() && (reader.apply)(signals) {
                    self.status_dirty.store(true, Ordering::Release);
                }

                reader.pending = if pending { (reader.stamp)() } else { None };
            }

            // Preserve title transitions independently from the coalesced status.
            if !title_changes.is_empty() && active_sink.is_some() {
                self.title_changes.lock().extend(title_changes);
            }

            (active_sink, terminal_replies)
        };

        if let Some(sink) = active_sink.as_ref() {
            // Set the edge-triggered gate before the non-blocking send. The output handler clears it before
            // sweeping sticky screen/title state, so a read racing that acknowledgement is either swept by the
            // current turn or publishes the next wakeup.
            if sink
                .output_wakeup_pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                match crate::pty::session::try_send_pty_event(&sink.sender, PtyEvent::OutputReady)? {
                    PtyEventSendOutcome::Sent => {}
                    PtyEventSendOutcome::Full(PtyEvent::OutputReady) => {
                        // The receiver has no queued wakeup to consume; let later output retry once capacity opens.
                        sink.output_wakeup_pending.store(false, Ordering::Release);
                    }
                    PtyEventSendOutcome::Disconnected(PtyEvent::OutputReady) => {
                        sink.output_current.store(false, Ordering::Release);
                        *active_sink = None;
                    }
                    PtyEventSendOutcome::Full(PtyEvent::Exited)
                    | PtyEventSendOutcome::Disconnected(PtyEvent::Exited) => {
                        return Err(report!("Unexpected muxr pty exit event while sending output"));
                    }
                }
            }
        }

        drop(active_sink);

        #[cfg(test)]
        {
            let mut generation = self.output_waiter.0.lock();
            *generation = generation.saturating_add(1);
            drop(generation);
            self.output_waiter.1.notify_all();
        }

        Ok(terminal_replies)
    }

    fn take_title_changes(&self) -> Vec<Option<String>> {
        let mut title_changes = self.title_changes.lock();

        // Transfer the queue allocation and reset it under the lock, without copying or collecting while locked.
        std::mem::take(&mut *title_changes)
    }

    fn take_screen_dirty(&self) -> PtyScreenDmg {
        if self.screen_dirty.swap(false, Ordering::AcqRel) {
            PtyScreenDmg::Dirty
        } else {
            PtyScreenDmg::Clean
        }
    }

    fn acknowledge_output_wakeup(&self) {
        if let Some(sink) = self.active_sink.lock().as_ref() {
            sink.output_wakeup_pending.store(false, Ordering::Release);
        }
    }

    fn retry_output_wakeup(&self) -> rootcause::Result<()> {
        if !self.screen_dirty.load(Ordering::Acquire)
            && !self.status_dirty.load(Ordering::Acquire)
            && self.title_changes.lock().is_empty()
        {
            return Ok(());
        }

        let mut active_sink = self.active_sink.lock();

        let Some(sink) = active_sink.as_ref() else {
            return Ok(());
        };

        if sink
            .output_wakeup_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(());
        }

        match crate::pty::session::try_send_pty_event(&sink.sender, PtyEvent::OutputReady)? {
            PtyEventSendOutcome::Sent => {}
            PtyEventSendOutcome::Full(PtyEvent::OutputReady) => {
                sink.output_wakeup_pending.store(false, Ordering::Release);
            }
            PtyEventSendOutcome::Disconnected(PtyEvent::OutputReady) => {
                sink.output_current.store(false, Ordering::Release);
                *active_sink = None;
            }
            PtyEventSendOutcome::Full(PtyEvent::Exited) | PtyEventSendOutcome::Disconnected(PtyEvent::Exited) => {
                return Err(report!("Unexpected muxr pty exit event while retrying output"));
            }
        }

        drop(active_sink);

        Ok(())
    }

    fn mark_exited(&self, exit_status: PtyExitStatus) -> rootcause::Result<()> {
        let mut stored_exit_status = self.exit_status.lock();

        if stored_exit_status.is_none() {
            *stored_exit_status = Some(exit_status);
        }

        drop(stored_exit_status);

        self.exited.store(true, Ordering::Release);
        // Detached sessions have no active PTY sink; notify the server loop so it can reap sticky exit state.
        self.pane_exit_notify.notify_one();

        let mut active_sink = self.active_sink.lock();

        if let Some(sink) = active_sink.as_ref() {
            match crate::pty::session::try_send_pty_event(&sink.sender, PtyEvent::Exited)? {
                PtyEventSendOutcome::Sent => {}
                PtyEventSendOutcome::Full(_) => {
                    crate::session::tracing::pty::exit_wakeup_not_queued("channel_full");
                }
                PtyEventSendOutcome::Disconnected(_) => {
                    crate::session::tracing::pty::exit_wakeup_not_queued("channel_disconnected");
                    sink.output_current.store(false, Ordering::Release);
                    *active_sink = None;
                }
            }
        }

        drop(active_sink);

        Ok(())
    }
}

enum PtyEventSendOutcome {
    Disconnected(PtyEvent),
    Full(PtyEvent),
    Sent,
}

// `kanal::try_send` reports a full queue as `Ok(false)` and drops the event. Keep the event explicit so
// `OutputReady` coalescing and `Exited` best-effort wakeups remain auditable at muxr's PTY boundary.
fn try_send_pty_event(sender: &Sender<PtyEvent>, event: PtyEvent) -> rootcause::Result<PtyEventSendOutcome> {
    let mut pending = Some(event);

    match sender.try_send_option(&mut pending) {
        Ok(true) => Ok(PtyEventSendOutcome::Sent),
        Ok(false) => Ok(PtyEventSendOutcome::Full(pending_pty_event(pending)?)),
        Err(SendError::Closed | SendError::ReceiveClosed) => {
            Ok(PtyEventSendOutcome::Disconnected(pending_pty_event(pending)?))
        }
    }
}

fn pending_pty_event(pending: Option<PtyEvent>) -> rootcause::Result<PtyEvent> {
    pending.ok_or_else(|| report!("Lost the PTY event after a failed send through kanal"))
}

const fn pty_size(size: &TerminalSize) -> PtySize {
    PtySize {
        rows: size.rows(),
        cols: size.cols(),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn spawn_reader_thread(
    mut reader: Box<dyn Read + Send>,
    state: Arc<PtyState>,
    writer: PtyWriter,
) -> rootcause::Result<JoinHandle<()>> {
    // Raw OS threads do not inherit thread-local tracing state, so carry both the dispatcher and span explicitly.
    let span = tracing::Span::current();
    let dispatch = dispatcher::get_default(Clone::clone);

    Ok(thread::Builder::new()
        .name("muxr-pty-reader".to_owned())
        .spawn(move || {
            dispatcher::with_default(&dispatch, || {
                let _guard = span.enter();
                run_reader_loop(&mut *reader, state.as_ref(), &writer);
            });
        })
        .context("failed to spawn muxr pty reader thread")?)
}

fn kill_child(child_killer: &Mutex<Box<dyn ChildKiller + Send + Sync>>) {
    let _ = child_killer.lock().kill().inspect_err(|error| {
        pty::shutdown_failed("kill_child", error);
    });
}

fn kill_and_wait_child(child: &mut dyn Child) -> Option<PtyExitStatus> {
    // Early setup failures can happen before the child wait thread owns the child, so cleanup must reap the killed
    // process here instead of relying on the normal wait-thread path.
    let _ = child.kill().inspect_err(|error| {
        pty::shutdown_failed("kill_child", error);
    });

    match child.wait() {
        Ok(exit_status) => Some(PtyExitStatus::from(&exit_status)),
        Err(error) => {
            pty::shutdown_failed("wait_child_after_kill", &error);

            None
        }
    }
}

fn spawn_child_wait_thread(child: PtyChild, state: &Arc<PtyState>) -> rootcause::Result<JoinHandle<()>> {
    // Raw OS threads do not inherit thread-local tracing state, so carry both the dispatcher and span explicitly.
    let span = tracing::Span::current();
    let dispatch = dispatcher::get_default(Clone::clone);

    // Keep the child recoverable until the wait thread is successfully spawned. Exactly one side takes it: the wait
    // thread on success, or the spawn-error cleanup path before any reaper exists.
    let child = Arc::new(Mutex::new(Some(child)));
    let thread_child = Arc::clone(&child);
    let thread_state = Arc::clone(state);

    match thread::Builder::new()
        .name("muxr-pty-child-wait".to_owned())
        .spawn(move || {
            dispatcher::with_default(&dispatch, || {
                let _guard = span.enter();

                let Some(mut child) = take_child_wait_handle(&thread_child) else {
                    return;
                };

                match child.wait() {
                    Ok(exit_status) => {
                        let _ = thread_state
                            .mark_exited(PtyExitStatus::from(&exit_status))
                            .inspect_err(|error| {
                                pty::shutdown_failed("mark_exited", error);
                            });
                    }
                    Err(error) => {
                        pty::shutdown_failed("wait_child", &error);
                    }
                }
            });
        }) {
        Ok(handle) => Ok(handle),
        Err(error) => {
            if let Some(mut child) = take_child_wait_handle(&child)
                && let Some(exit_status) = kill_and_wait_child(child.as_mut())
            {
                let _ = state.mark_exited(exit_status).inspect_err(|error| {
                    pty::shutdown_failed("mark_exited", error);
                });
            }

            Err(report!("Failed to spawn muxr pty child wait thread").attach(format!("error={error:#}")))
        }
    }
}

fn take_child_wait_handle(child: &SharedPtyChild) -> Option<PtyChild> {
    child.lock().take()
}

fn run_reader_loop(reader: &mut dyn Read, state: &PtyState, writer: &PtyWriter) {
    let mut buffer = [0; READ_BUFFER_SIZE];

    loop {
        match reader.read(&mut buffer) {
            Ok(0) => {
                // PTY EOF only means the slave side closed; the child may still be running
                // after redirecting stdio, so only the child wait thread is allowed to mark exit.
                break;
            }
            Err(_) => {
                // Read errors stop only the reader loop; the child wait thread still owns exit detection, and a later
                // input/write path will surface broken PTY state if it remains user-visible.
                break;
            }
            Ok(bytes_read) => {
                let Some(bytes) = buffer.get(..bytes_read) else {
                    break;
                };

                let terminal_replies = match state.append_output(bytes) {
                    Ok(terminal_replies) => terminal_replies,
                    Err(error) => {
                        pty::reader_stopped_after_error("append_output", &error);
                        break;
                    }
                };

                if writer
                    .write_terminal_replies(terminal_replies.as_ref())
                    .inspect_err(|error| {
                        pty::reader_stopped_after_error("write_terminal_replies", error);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use muxr_config::MuxrConfig;
    use muxr_core::SessionName;
    use test_that::prelude::*;

    use super::*;
    use crate::pty::event::PtyExitResult;

    #[derive(Debug)]
    struct RecordingChild {
        events: Arc<Mutex<Vec<&'static str>>>,
        exit_status: portable_pty::ExitStatus,
    }

    impl RecordingChild {
        fn new(events: Arc<Mutex<Vec<&'static str>>>, exit_code: u32) -> Self {
            Self {
                events,
                exit_status: portable_pty::ExitStatus::with_exit_code(exit_code),
            }
        }
    }

    impl ChildKiller for RecordingChild {
        fn kill(&mut self) -> std::io::Result<()> {
            self.events.lock().push("kill");

            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(RecordingChildKiller {
                events: Arc::clone(&self.events),
            })
        }
    }

    impl Child for RecordingChild {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(Some(self.exit_status.clone()))
        }

        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            self.events.lock().push("wait");

            Ok(self.exit_status.clone())
        }

        fn process_id(&self) -> Option<u32> {
            Some(42)
        }

        #[cfg(windows)]
        fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
            None
        }
    }

    #[derive(Debug)]
    struct RecordingChildKiller {
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl ChildKiller for RecordingChildKiller {
        fn kill(&mut self) -> std::io::Result<()> {
            self.events.lock().push("clone_kill");

            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            Box::new(Self {
                events: Arc::clone(&self.events),
            })
        }
    }

    #[test]
    fn test_kill_and_wait_child_when_child_exits_reaps_and_returns_exit_status() -> rootcause::Result<()> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut child = RecordingChild::new(Arc::clone(&events), 7);

        let exit_status = crate::pty::session::tests::kill_and_wait_child(&mut child)
            .ok_or_else(|| report!("Expected child exit status"))?;

        assert_that!(*events.lock(), eq(vec!["kill", "wait"]));
        assert_that!(
            exit_status,
            eq(PtyExitStatus {
                code: 7,
                result: PtyExitResult::Failed,
                signal: None,
            })
        );

        Ok(())
    }

    #[test]
    fn test_spawn_child_wait_thread_when_child_exits_marks_exit_status() -> rootcause::Result<()> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(pty_state(&terminal_size()?));

        let child_wait_handle = crate::pty::session::tests::spawn_child_wait_thread(
            Box::new(RecordingChild::new(Arc::clone(&events), 7)),
            &state,
        )?;

        child_wait_handle
            .join()
            .map_err(|_| report!("PTY child wait test thread panicked"))?;

        assert_that!(*events.lock(), eq(vec!["wait"]));
        assert_that!(state.exited.load(Ordering::Acquire), eq(true));
        assert_that!(
            *state.exit_status.lock(),
            eq(Some(PtyExitStatus {
                code: 7,
                result: PtyExitResult::Failed,
                signal: None,
            }))
        );

        Ok(())
    }

    #[test]
    fn test_spawn_reader_thread_when_pty_reaches_eof_does_not_mark_child_exited() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (writer, writer_handle) = writer::spawn(sink_pty_writer())?;

        let reader_handle = spawn_reader_thread(
            Box::new(std::io::Cursor::new(Vec::new())),
            Arc::clone(&state),
            writer.clone(),
        )?;

        reader_handle
            .join()
            .map_err(|_| report!("PTY reader test thread panicked"))?;

        writer.shutdown()?;

        writer_handle
            .join()
            .map_err(|_| report!("PTY writer test thread panicked"))?;

        assert_that!(state.exited.load(Ordering::Acquire), eq(false));
        assert_that!(state.exit_status.lock().as_ref(), none());

        Ok(())
    }

    #[test]
    fn test_pty_session_when_child_exits_sends_exit_event() -> rootcause::Result<()> {
        let session = PtySession::spawn(
            &ShellCmd::with_args("/bin/sh", ["-c", "sleep 0.1; exit 7"])?,
            "/tmp",
            &terminal_size()?,
            MuxrConfig::new()?.scrollback,
            Arc::new(tokio::sync::Notify::new()),
        )?;

        let handle = session.handle();
        let (sender, receiver) = kanal::bounded(1);
        let _guard = handle.attach_sink(sender);

        assert_that!(
            receiver.recv_timeout(Duration::from_secs(2)),
            ok(matches_pattern!(PtyEvent::Exited))
        );
        assert_that!(
            handle.exit_status(),
            eq(Some(PtyExitStatus {
                code: 7,
                signal: None,
                result: PtyExitResult::Failed,
            }))
        );

        drop(session);

        Ok(())
    }

    #[test]
    fn test_pty_state_mark_exited_when_exit_wakeup_channel_is_full_warns_and_keeps_sticky_state()
    -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);
        let output_current = Arc::new(AtomicBool::new(true));
        let (sender, _receiver) = kanal::bounded(0);

        *state.active_sink.lock() = Some(ActivePtySink {
            observer: None,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending: Arc::new(AtomicBool::new(false)),
            sender,
        });

        let session = SessionName::default_name()?;

        let log = crate::session::tracing::collect_test_log(&session, || {
            state.mark_exited(PtyExitStatus {
                code: 7,
                signal: None,
                result: PtyExitResult::Failed,
            })
        })?;

        assert_that!(state.exited.load(Ordering::Acquire), eq(true));
        assert_that!(output_current.load(Ordering::Acquire), eq(true));
        assert_that!(state.active_sink.lock().as_ref().map(|_| ()), some(eq(())));
        assert_that!(
            *state.exit_status.lock(),
            eq(Some(PtyExitStatus {
                code: 7,
                signal: None,
                result: PtyExitResult::Failed,
            }))
        );
        assert_that!(log, contains_substring("kind=\"pty_exit_wakeup_not_queued\""));
        assert_that!(log, contains_substring("reason=\"channel_full\""));

        Ok(())
    }

    #[test]
    fn test_pty_state_mark_exited_when_sink_receiver_is_dropped_clears_active_sink() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);
        let output_current = Arc::new(AtomicBool::new(true));
        let (sender, receiver) = kanal::bounded(1);

        *state.active_sink.lock() = Some(ActivePtySink {
            observer: None,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending: Arc::new(AtomicBool::new(false)),
            sender,
        });

        drop(receiver);
        let session = SessionName::default_name()?;

        let log = crate::session::tracing::collect_test_log(&session, || {
            state.mark_exited(PtyExitStatus {
                code: 7,
                signal: None,
                result: PtyExitResult::Failed,
            })
        })?;

        assert_that!(state.exited.load(Ordering::Acquire), eq(true));
        assert_that!(state.active_sink.lock().as_ref().map(|_| ()), none());
        assert_that!(output_current.load(Ordering::Acquire), eq(false));
        assert_that!(
            *state.exit_status.lock(),
            eq(Some(PtyExitStatus {
                code: 7,
                signal: None,
                result: PtyExitResult::Failed,
            }))
        );
        assert_that!(log, contains_substring("kind=\"pty_exit_wakeup_not_queued\""));
        assert_that!(log, contains_substring("reason=\"channel_disconnected\""));

        Ok(())
    }

    #[test]
    fn test_attach_sink_when_output_arrives_after_attach_delivers_live_event() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));

        assert_replies_eq(&(state.append_output(b"before")?), &[]);

        let (sender, receiver) = kanal::bounded(1);

        let _guard = state.attach_sink(sender);

        assert_replies_eq(&(state.append_output(b"after")?), &[]);

        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));

        Ok(())
    }

    #[test]
    fn test_append_output_when_sink_receiver_is_dropped_clears_active_sink() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);
        let output_current = Arc::new(AtomicBool::new(true));
        let (sender, receiver) = kanal::bounded(1);

        *state.active_sink.lock() = Some(ActivePtySink {
            observer: None,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending: Arc::new(AtomicBool::new(false)),
            sender,
        });

        drop(receiver);

        assert_replies_eq(&(state.append_output(b"lost client")?), &[]);

        assert_that!(state.active_sink.lock().as_ref().map(|_| ()), none());
        assert_that!(output_current.load(Ordering::Acquire), eq(false));

        Ok(())
    }

    #[test]
    fn test_attach_sink_when_output_arrived_before_attach_clears_screen_dirty() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));

        assert_replies_eq(&(state.append_output(b"before")?), &[]);
        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Dirty));
        assert_replies_eq(&(state.append_output(b"before again")?), &[]);

        let (sender, _receiver) = kanal::bounded(1);

        let _guard = state.attach_sink(sender);

        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Clean));

        Ok(())
    }

    #[test]
    fn test_append_output_when_title_only_changes_does_not_mark_screen_dirty() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (sender, receiver) = kanal::bounded(2);
        let _guard = state.attach_sink(sender);

        assert_replies_eq(&(state.append_output(b"\x1b]2;~\x07")?), &[]);
        assert_replies_eq(&(state.append_output(b"\x1b]2;work\x07")?), &[]);

        assert_that!(
            state
                .active_sink
                .lock()
                .as_ref()
                .is_some_and(|sink| sink.output_wakeup_pending.load(Ordering::Acquire)),
            eq(true)
        );

        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Clean));
        assert_that!(
            state.take_title_changes(),
            eq(vec![Some("~".to_owned()), Some("work".to_owned())])
        );
        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));
        assert_that!(receiver.try_recv(), ok(none()));

        Ok(())
    }

    #[test]
    fn test_append_output_sends_one_wakeup_per_acknowledged_wave() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (sender, receiver) = kanal::bounded(2);
        let _guard = state.attach_sink(sender);

        assert_replies_eq(&(state.append_output(b"first")?), &[]);
        assert_replies_eq(&(state.append_output(b"second")?), &[]);

        assert_that!(
            state
                .active_sink
                .lock()
                .as_ref()
                .is_some_and(|sink| sink.output_wakeup_pending.load(Ordering::Acquire)),
            eq(true)
        );

        state.acknowledge_output_wakeup();

        assert_replies_eq(&(state.append_output(b"third")?), &[]);

        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));
        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));
        assert_that!(receiver.try_recv(), ok(none()));

        Ok(())
    }

    #[test]
    fn test_session_output_wakeup_gate_coalesces_multiple_panes() -> rootcause::Result<()> {
        let first = Arc::new(pty_state(&terminal_size()?));
        let second = Arc::new(pty_state(&terminal_size()?));
        let (sender, receiver) = kanal::bounded(2);
        let output_wakeup_pending = Arc::new(AtomicBool::new(false));
        let _first_guard = first.attach_sink_with_output_wakeup(sender.clone(), Arc::clone(&output_wakeup_pending));
        let _second_guard = second.attach_sink_with_output_wakeup(sender, Arc::clone(&output_wakeup_pending));

        assert_replies_eq(&(first.append_output(b"first pane")?), &[]);
        assert_replies_eq(&(second.append_output(b"second pane")?), &[]);

        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));
        assert_that!(receiver.try_recv(), ok(none()));
        assert_that!(first.take_screen_dirty(), eq(PtyScreenDmg::Dirty));
        assert_that!(second.take_screen_dirty(), eq(PtyScreenDmg::Dirty));

        Ok(())
    }

    #[test]
    fn test_append_output_when_wakeup_channel_is_full_retries_after_capacity_opens() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);
        let (sender, receiver) = kanal::bounded(1);
        sender.send(PtyEvent::Exited)?;
        let output_current = Arc::new(AtomicBool::new(true));

        *state.active_sink.lock() = Some(ActivePtySink {
            observer: None,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending: Arc::new(AtomicBool::new(false)),
            sender,
        });

        assert_replies_eq(&(state.append_output(b"first")?), &[]);

        assert_that!(
            state
                .active_sink
                .lock()
                .as_ref()
                .is_some_and(|sink| !sink.output_wakeup_pending.load(Ordering::Acquire)),
            eq(true)
        );
        assert_that!(receiver.recv(), ok(eq(PtyEvent::Exited)));

        state.retry_output_wakeup()?;

        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));

        Ok(())
    }

    #[test]
    fn test_output_after_acknowledgement_before_sweep_is_not_missed() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (sender, receiver) = kanal::bounded(2);
        let _guard = state.attach_sink(sender);

        assert_replies_eq(&(state.append_output(b"before acknowledgement")?), &[]);

        state.acknowledge_output_wakeup();

        assert_replies_eq(&(state.append_output(b"after acknowledgement")?), &[]);

        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Dirty));
        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));
        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));

        Ok(())
    }

    #[test]
    fn test_append_output_when_visible_output_arrives_marks_screen_dirty_until_taken() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);

        assert_replies_eq(&(state.append_output(b"visible")?), &[]);

        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Dirty));
        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Clean));

        Ok(())
    }

    #[test]
    fn test_append_output_when_only_mouse_mode_changes_marks_render_dirty() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);

        assert_replies_eq(&(state.append_output(b"\x1b[?1002h\x1b[?1006h")?), &[]);

        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Dirty));

        Ok(())
    }

    #[test]
    fn test_append_output_when_sink_is_full_coalesces_without_blocking() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);
        let (sender, receiver) = kanal::bounded(1);
        let output_current = Arc::new(AtomicBool::new(true));

        *state.active_sink.lock() = Some(ActivePtySink {
            observer: None,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending: Arc::new(AtomicBool::new(false)),
            sender,
        });

        assert_replies_eq(&(state.append_output(b"first")?), &[]);
        assert_replies_eq(&(state.append_output(b"second")?), &[]);

        assert_that!(state.active_sink.lock().as_ref().map(|_| ()), some(eq(())));
        assert_that!(output_current.load(Ordering::Acquire), eq(true));
        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Dirty));
        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Clean));
        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));

        Ok(())
    }

    #[test]
    fn test_append_output_when_sink_is_full_and_title_changes_preserves_title_changes() -> rootcause::Result<()> {
        let state = pty_state(&terminal_size()?);
        let (sender, receiver) = kanal::bounded(1);
        let output_current = Arc::new(AtomicBool::new(true));

        *state.active_sink.lock() = Some(ActivePtySink {
            observer: None,
            output_current: Arc::clone(&output_current),
            output_wakeup_pending: Arc::new(AtomicBool::new(false)),
            sender,
        });

        assert_replies_eq(&(state.append_output(b"first")?), &[]);
        assert_replies_eq(&(state.append_output(b"\x1b]2;cargo test\x07\x1b]2;~\x07")?), &[]);

        assert_that!(
            state.take_title_changes(),
            eq(vec![Some("cargo test".to_owned()), Some("~".to_owned())])
        );
        assert_that!(receiver.recv(), ok(eq(PtyEvent::OutputReady)));

        Ok(())
    }

    #[test]
    fn test_spawn_reader_thread_when_terminal_reply_write_fails_carries_current_span() -> rootcause::Result<()> {
        let session: SessionName = "work".parse()?;
        let state = Arc::new(pty_state(&terminal_size()?));

        let log = crate::session::tracing::collect_test_log(&session, || {
            let span = tracing::info_span!("muxr_session", session = %session);
            let _guard = span.enter();
            let (writer, writer_handle) = writer::spawn(failing_pty_writer())?;

            let reader_handle = crate::pty::session::tests::spawn_reader_thread(
                Box::new(std::io::Cursor::new(b"\x1b[6n".to_vec())),
                Arc::clone(&state),
                writer.clone(),
            )?;

            reader_handle
                .join()
                .map_err(|_| report!("PTY reader test thread panicked"))?;

            let _shutdown = writer.shutdown();

            writer_handle
                .join()
                .map_err(|_| report!("PTY writer test thread panicked"))?;

            Ok(())
        })?;

        assert_that!(log, contains_substring("kind=\"pty_writer_stopped_after_error\""));
        assert_that!(log, contains_substring("event=\"write_batch\""));
        assert_that!(log, contains_substring("session=work"));
        assert_that!(log, contains_substring("test pty writer failed"));

        Ok(())
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("test pty writer failed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn test_status_when_exit_occupies_channel_retries_without_screen_damage() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (sender, receiver) = kanal::bounded(1);
        sender.send(PtyEvent::Exited)?;
        let _guard = state.install_sink(sender, Arc::default(), Some(test_observer(Arc::default())));

        let replies = state.append_output(b"\x1b]7501;state=working\x07")?;

        assert_replies_eq(&replies, &[]);
        assert_that!(state.take_screen_dirty(), eq(PtyScreenDmg::Clean));
        assert_that!(state.take_title_changes(), eq(Vec::new()));
        assert_that!(receiver.try_recv()?, eq(Some(PtyEvent::Exited)));

        state.acknowledge_output_wakeup();
        state.retry_output_wakeup()?;

        assert_that!(receiver.try_recv()?, eq(Some(PtyEvent::OutputReady)));
        assert_that!(state.status_dirty.load(Ordering::Acquire), eq(true));

        Ok(())
    }

    #[test]
    fn test_fragment_when_observed_identity_changes_ignores_only_stale_frame() -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (sender, _receiver) = kanal::bounded(1);
        let changed = Arc::new(AtomicBool::new(false));
        let _guard = state.install_sink(sender, Arc::default(), Some(test_observer(Arc::clone(&changed))));

        let replies = state.append_output(b"\x1b]7501;state=")?;

        assert_replies_eq(&replies, &[]);

        changed.store(true, Ordering::Release);

        let replies = state.append_output(b"working\x07\x1b]7501;state=")?;

        assert_replies_eq(&replies, &[]);
        assert_that!(state.status_dirty.load(Ordering::Acquire), eq(false));

        let replies = state.append_output(b"done\x07")?;

        assert_replies_eq(&replies, &[]);
        assert_that!(state.status_dirty.load(Ordering::Acquire), eq(true));

        Ok(())
    }

    #[rstest::rstest]
    #[case::detached(false)]
    #[case::replaced(true)]
    fn test_attach_when_frame_spans_sinks_ignores_old_status_and_titles(
        #[case] replace: bool,
    ) -> rootcause::Result<()> {
        let state = Arc::new(pty_state(&terminal_size()?));
        let (sender, _receiver) = kanal::bounded(1);
        let old = replace.then(|| state.attach_sink(sender.clone()));

        let replies = state.append_output(b"\x1b]0;old\x07\x1b]7501;state=")?;

        assert_replies_eq(&replies, &[]);

        let guard = state.install_sink(sender.clone(), Arc::default(), Some(test_observer(Arc::default())));
        drop(old);

        let replies = state.append_output(b"done\x07")?;

        assert_replies_eq(&replies, &[]);
        assert_that!(state.status_dirty.load(Ordering::Acquire), eq(false));
        assert_that!(state.take_title_changes(), eq(Vec::new()));

        let replies = state.append_output(b"\x1b]0;stale")?;

        assert_replies_eq(&replies, &[]);

        let _next = state.install_sink(sender, Arc::default(), Some(test_observer(Arc::default())));
        drop(guard);

        let replies = state.append_output(b"\x07\x1b]7501;state=working\x07")?;

        assert_replies_eq(&replies, &[]);
        assert_that!(state.take_title_changes(), eq(Vec::new()));
        assert_that!(state.terminal.lock().title(), eq(Some("old".to_owned())));
        assert_that!(state.status_dirty.load(Ordering::Acquire), eq(true));

        Ok(())
    }

    fn assert_replies_eq(replies: &TerminalReplies, expected: &[Vec<u8>]) {
        assert_that!(replies.as_ref(), eq(expected));
    }

    fn test_observer(changed: Arc<AtomicBool>) -> AgentObserver {
        AgentObserver {
            apply: Box::new(|signals| matches!(signals.as_slice(), [AgentSignal::Status(_)])),
            pending: None,
            stamp: Box::new(move || Some((42, u64::from(changed.load(Ordering::Acquire))))),
        }
    }

    fn pty_state(size: &TerminalSize) -> PtyState {
        PtyState {
            active_sink: Mutex::new(None),
            exited: AtomicBool::new(false),
            exit_status: Mutex::new(None),
            pane_exit_notify: Arc::new(tokio::sync::Notify::new()),
            output_waiter: (Mutex::new(0), Condvar::new()),
            status_dirty: AtomicBool::new(false),
            screen_dirty: AtomicBool::new(false),
            terminal: Mutex::new(TerminalState::with_scrollback(
                size,
                MuxrConfig::new().unwrap().scrollback,
            )),
            title_changes: Mutex::new(Vec::new()),
        }
    }

    fn terminal_size() -> rootcause::Result<TerminalSize> {
        TerminalSize::new(80, 24)
    }

    fn sink_pty_writer() -> Box<dyn Write + Send> {
        Box::new(std::io::sink())
    }

    fn failing_pty_writer() -> Box<dyn Write + Send> {
        Box::new(FailingWriter)
    }
}

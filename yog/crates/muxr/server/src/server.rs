use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::Arc;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use muxr_config::MuxrConfig;
use muxr_core::SessionName;
use muxr_core::SessionPaths;
use muxr_core::TerminalSize;
use muxr_transport::ServerConnection;
use muxr_transport::ServerListener;
use rootcause::Report;
use rootcause::prelude::ResultExt;
use rootcause::report;
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::Sender;
use tokio::task::JoinSet;

use crate::client::tasks;
use crate::pane::runtime::PaneRuntimeSetStatus;
use crate::pty::ShellCmd;
use crate::session::delete;
use crate::session::delete::DeleteSessionRequest;
use crate::session::delete::DeleteSessions;
use crate::session::files;
use crate::session::files::ServerFilesGuard;
use crate::session::files::prepare_session_dirs;
use crate::session::runtime::CLIENT_HANDSHAKE_CHANNEL_LIMIT;
use crate::session::runtime::ReapResult;
use crate::session::runtime::SessionClientHandshake;
use crate::session::runtime::SessionClientTaskMessage;
use crate::session::runtime::SessionHandshakeOutcome;
use crate::session::runtime::SessionRuntime;
use crate::session::runtime::SessionRuntimeShutdownMessage;
use crate::session::tracing::server;
use crate::state::SessionLayout;
use crate::state::SessionMetadata;

const CLIENT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const CLIENT_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub client_heartbeat_interval: Duration,
    pub client_heartbeat_timeout: Duration,
    pub client_write_timeout: Duration,
    pub external_layout: Option<PathBuf>,
    pub user_config: Arc<MuxrConfig>,
    pub session: SessionName,
    pub paths: SessionPaths,
    max_accepted_connections: Option<usize>,
    pub shell_cmd: ShellCmd,
}

/// Run the muxr server for one internally launched session.
///
/// `external_layout` is a one-shot seed for brand-new sessions; persisted layout metadata remains authoritative.
///
/// # Errors
/// - Server startup, socket IO, PTY setup, or pid file persistence fails.
pub fn serve_session(session: &SessionName, external_layout: Option<PathBuf>) -> rootcause::Result<()> {
    let paths = SessionPaths::from_home(session)?;

    let config = ServerConfig {
        client_heartbeat_interval: CLIENT_HEARTBEAT_INTERVAL,
        client_heartbeat_timeout: CLIENT_HEARTBEAT_TIMEOUT,
        client_write_timeout: CLIENT_WRITE_TIMEOUT,
        external_layout,
        user_config: Arc::new(MuxrConfig::new()?),
        session: session.clone(),
        paths,
        max_accepted_connections: None,
        shell_cmd: ShellCmd::default_from_env()?,
    };

    tokio::runtime::Runtime::new()
        .context("failed to build muxr tokio runtime")?
        .block_on(async {
            prepare_session_dirs(&config.paths)?;

            // The public muxr CLI/client is short-lived or foreground UI; the dedicated server owns this guard so
            // non-blocking log writes flush for the full session without carrying the appender worker in CLI memory.
            let _session_tracing =
                crate::session::tracing::SessionTracing::install_global(&config.paths, &config.session)?;

            serve_session_traced(&config).await
        })
}

pub fn unix_timestamp_millis() -> rootcause::Result<u64> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("failed to read system time for muxr layout metadata")?
        .as_millis();

    Ok(u64::try_from(millis).context("Layout metadata timestamp overflowed")?)
}

/// Build metadata for panes spawned from the currently active pane.
///
/// New panes inherit the active pane cwd because the server process cwd does not follow interactive `cd` cmds.
pub fn active_pane_session_metadata(
    config: &ServerConfig,
    layout: &SessionLayout,
) -> rootcause::Result<SessionMetadata> {
    let active_pane_id = layout.active_pane_id()?;

    let cwd = layout
        .pane(active_pane_id)
        .map(|pane| pane.cwd.clone())
        .ok_or_else(|| {
            report!("Active pane is missing from server layout").attach(format!("pane_id={active_pane_id}"))
        })?;

    Ok(SessionMetadata {
        cmd_label: config.shell_cmd.label(),
        cwd,
        started_at: unix_timestamp_millis()?,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConnectionAccepting {
    Accepting,
    Draining,
}

struct SessionHandshakeContext<'a> {
    client_task_sender: &'a Sender<SessionClientTaskMessage>,
    config: &'a ServerConfig,
    delete_sessions: &'a Arc<DeleteSessions>,
}

#[tracing::instrument(name = "muxr_session", skip_all, fields(session = %config.session))]
async fn serve_session_traced(config: &ServerConfig) -> rootcause::Result<()> {
    server::starting(&config.paths);

    serve_prepared_async(config).await.inspect_err(|error| {
        // Fatal server errors are logged once at the session boundary after lower layers add context. Handled,
        // swallowed, or downgraded errors must log at their handling site because they never reach this boundary.
        server::error(error);
    })
}

impl TryFrom<&ServerConfig> for SessionMetadata {
    type Error = Report;

    fn try_from(config: &ServerConfig) -> rootcause::Result<Self> {
        Ok(Self {
            cmd_label: config.shell_cmd.label(),
            cwd: env::current_dir()
                .context("failed to read muxr server cwd")?
                .to_string_lossy()
                .into_owned(),
            started_at: unix_timestamp_millis()?,
        })
    }
}

async fn serve_prepared_async(config: &ServerConfig) -> rootcause::Result<()> {
    if matches!(config.max_accepted_connections, Some(0)) {
        return Ok(());
    }

    let listener = ServerListener::bind(&config.paths.socket)?;

    // Own the socket file as soon as bind succeeds so later startup failures do not leave stale sockets.
    let _files_guard = ServerFilesGuard {
        paths: config.paths.clone(),
    };

    files::secure_socket_file(&config.paths.socket)?;
    fs::write(&config.paths.pid, process::id().to_string()).context("failed to write muxr server pid")?;
    let initial_size = TerminalSize::new(80, 24)?;
    let pane_exit_notify = Arc::new(Notify::new());
    let runtime = SessionRuntime::spawn(config, &initial_size, Arc::clone(&pane_exit_notify))?;
    runtime.persist_metadata(&config.paths)?;
    server::ready(&config.paths);

    run_session_server(config, &listener, &pane_exit_notify, runtime, JoinSet::new()).await
}

async fn run_session_server(
    config: &ServerConfig,
    listener: &ServerListener,
    pane_exit_notify: &Notify,
    mut runtime: SessionRuntime,
    mut client_tasks: JoinSet<rootcause::Result<()>>,
) -> rootcause::Result<()> {
    let delete_sessions = Arc::new(DeleteSessions::default());
    let (handshake_sender, mut handshake_receiver) = mpsc::channel(CLIENT_HANDSHAKE_CHANNEL_LIMIT);
    let (client_task_sender, mut client_task_receiver) = mpsc::channel(1);

    let handshake_context = SessionHandshakeContext {
        client_task_sender: &client_task_sender,
        config,
        delete_sessions: &delete_sessions,
    };

    let mut accepted_connections = 0_usize;
    let mut accepting_connections = ConnectionAccepting::Accepting;
    let mut client_task_error = None;

    let shutdown_message = loop {
        drain_session_runtime_messages(
            &mut runtime,
            &handshake_context,
            &mut client_task_receiver,
            &mut handshake_receiver,
            &mut client_tasks,
        )
        .await?;

        // Reap pane exits before returning a client failure observed by the previous select.
        if let Some(message) = runtime_shutdown_message(&mut runtime, config, &delete_sessions)? {
            break message;
        }

        if let Some(error) = client_task_error.take() {
            return Err(error);
        }

        // The message drain above handles messages queued by tasks before they were joined.
        if accepting_connections == ConnectionAccepting::Draining && client_tasks.is_empty() {
            break SessionRuntimeShutdownMessage::AcceptedConnectionLimitReached;
        }

        tokio::select! {
            biased;
            message = client_task_receiver.recv() => {
                if let Some(message) = message {
                    runtime.handle_client_task_message(message);
                }
            }
            handshake = handshake_receiver.recv() => {
                if let Some(handshake) = handshake {
                    self::handle_session_handshake(
                        &mut runtime,
                        &handshake_context,
                        handshake,
                        &mut client_tasks,
                    ).await?;
                }
            }
            Some(result) = client_tasks.join_next() => {
                client_task_error = tasks::client_task_result(result).err();
            }
            accepted = listener.accept(), if accepting_connections == ConnectionAccepting::Accepting => {
                self::handle_accepted_connection(
                    config,
                    accepted?,
                    &handshake_sender,
                    &mut accepted_connections,
                    &mut accepting_connections,
                    &mut client_tasks,
                )?;
            }
            () = pane_exit_notify.notified() => {
                // Pane exit state is sticky in the runtimes; wake up so the next loop iteration can reap it.
            }
        }
    };

    server::shutdown(shutdown_message.as_str());
    // Shutdown cancels only pre-attach handshakes; while the loop is live they still use bounded backpressure.
    handshake_receiver.close();
    let join_result = tasks::join_client_tasks(client_tasks).await;
    let task_result = client_task_error.map_or(join_result, Err);

    while let Ok(message) = client_task_receiver.try_recv() {
        runtime.handle_client_task_message(message);
    }

    let cleanup_result = if matches!(shutdown_message, SessionRuntimeShutdownMessage::DeleteSessionRequested)
        || delete_sessions.request_state() == DeleteSessionRequest::Requested
    {
        drop(runtime);

        delete::remove_session_files(&config.paths)
    } else {
        Ok(())
    };

    match (task_result, cleanup_result) {
        (Err(mut task_error), Err(cleanup_error)) => {
            task_error.children_mut().push(cleanup_error.into_cloneable());

            Err(task_error)
        }
        (result, Ok(())) | (Ok(()), result) => result,
    }
}

fn runtime_shutdown_message(
    runtime: &mut SessionRuntime,
    config: &ServerConfig,
    delete_sessions: &DeleteSessions,
) -> rootcause::Result<Option<SessionRuntimeShutdownMessage>> {
    if delete_sessions.request_state() == DeleteSessionRequest::Requested {
        return Ok(Some(SessionRuntimeShutdownMessage::DeleteSessionRequested));
    }

    if matches!(runtime.reap_exited_panes(config)?, ReapResult::Final) {
        return Ok(Some(SessionRuntimeShutdownMessage::FinalPaneExited));
    }

    if runtime.pane_runtime_set_status() == PaneRuntimeSetStatus::Empty {
        return Ok(Some(SessionRuntimeShutdownMessage::PaneRuntimeSetEmpty));
    }

    Ok(None)
}

fn handle_accepted_connection(
    config: &ServerConfig,
    connection: ServerConnection,
    handshake_sender: &Sender<SessionClientHandshake>,
    accepted_connections: &mut usize,
    accepting_connections: &mut ConnectionAccepting,
    client_tasks: &mut JoinSet<rootcause::Result<()>>,
) -> rootcause::Result<()> {
    *accepted_connections = accepted_connections
        .checked_add(1)
        .ok_or_else(|| report!("Accepted connection count overflowed"))?;

    tasks::spawn_client_handshake_task(connection, handshake_sender, client_tasks);

    if let Some(max_accepted_connections) = config.max_accepted_connections
        && *accepted_connections >= max_accepted_connections
    {
        *accepting_connections = ConnectionAccepting::Draining;
    }

    Ok(())
}

async fn drain_session_runtime_messages(
    runtime: &mut SessionRuntime,
    context: &SessionHandshakeContext<'_>,
    client_task_receiver: &mut Receiver<SessionClientTaskMessage>,
    handshake_receiver: &mut Receiver<SessionClientHandshake>,
    client_tasks: &mut JoinSet<rootcause::Result<()>>,
) -> rootcause::Result<()> {
    while let Ok(message) = client_task_receiver.try_recv() {
        runtime.handle_client_task_message(message);
    }

    while let Ok(handshake) = handshake_receiver.try_recv() {
        handle_session_handshake(runtime, context, handshake, client_tasks).await?;
    }

    Ok(())
}

async fn handle_session_handshake(
    runtime: &mut SessionRuntime,
    context: &SessionHandshakeContext<'_>,
    handshake: SessionClientHandshake,
    client_tasks: &mut JoinSet<rootcause::Result<()>>,
) -> rootcause::Result<()> {
    let SessionClientHandshake {
        mut connection,
        message,
    } = handshake;

    match runtime.handle_handshake_message(context.config, message) {
        SessionHandshakeOutcome::AttachAccepted(attach_request) => {
            let client_session_task_runtime = runtime
                .client_session_task_runtime(context.client_task_sender.clone(), Arc::clone(context.delete_sessions))?;

            tasks::spawn_client_session_task(
                context.config,
                client_session_task_runtime,
                connection,
                attach_request,
                client_tasks,
            );
        }
        SessionHandshakeOutcome::DeleteSessionRequested => {
            delete::handle_handshake_delete(
                &mut connection,
                context.delete_sessions.as_ref(),
                context.config.client_write_timeout,
            )
            .await?;
        }
        SessionHandshakeOutcome::NoClient => {}
        SessionHandshakeOutcome::Respond(event) => {
            let _sent =
                tasks::send_connection_event_with_timeout(&mut connection, &event, context.config.client_write_timeout)
                    .await?;
        }
    }

    Ok(())
}

#[cfg(test)]
pub mod test_helpers {
    use std::path::Path;
    use std::time::Duration;

    use muxr_config::MuxrConfig;
    use muxr_core::SessionName;
    use muxr_core::SessionPaths;

    use crate::pty::ShellCmd;
    use crate::server::ServerConfig;

    const TEST_CLIENT_HEARTBEAT_INTERVAL: Duration = Duration::from_millis(100);
    const TEST_CLIENT_HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(500);
    const TEST_CLIENT_WRITE_TIMEOUT: Duration = Duration::from_millis(500);

    pub fn session_paths(base: &Path, raw: &str) -> rootcause::Result<(SessionName, SessionPaths)> {
        let session = raw.parse()?;
        let state_root = base.join("muxr");
        let root = state_root.join("sessions").join(raw);

        Ok((
            session,
            SessionPaths {
                socket: state_root.join("s").join(format!("{raw}.sock")),
                pid: root.join("server.pid"),
                layout: root.join("layout.json"),
                panes: root.join("panes"),
                root,
            },
        ))
    }

    pub fn shell_cmd(program: &str) -> ShellCmd {
        ShellCmd::new(program).expect("test shell cmd must have a nonempty program path")
    }

    pub fn shell_cmd_with_args(program: &str, args: &[&str]) -> ShellCmd {
        ShellCmd::with_args(program, args.iter().copied()).expect("test shell cmd must have valid args")
    }

    pub fn server_config(base: &Path, raw: &str) -> rootcause::Result<ServerConfig> {
        let (session, paths) = session_paths(base, raw)?;

        Ok(ServerConfig {
            client_heartbeat_interval: TEST_CLIENT_HEARTBEAT_INTERVAL,
            client_heartbeat_timeout: TEST_CLIENT_HEARTBEAT_TIMEOUT,
            client_write_timeout: TEST_CLIENT_WRITE_TIMEOUT,
            external_layout: None,
            user_config: std::sync::Arc::new(MuxrConfig::new()?),
            session,
            paths,
            max_accepted_connections: None,
            shell_cmd: shell_cmd("/bin/sh"),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::thread;
    use std::time::Instant;

    use muxr_core::AttachRequest;
    use muxr_core::ClientKey;
    use muxr_core::ClientKeyCode;
    use muxr_core::ClientKeyModifiers;
    use muxr_core::ClientMouseEvent;
    use muxr_core::ClientMousePosition;
    use muxr_core::ClientRequest;
    use muxr_core::LayoutSnapshot;
    use muxr_core::PaneId;
    use muxr_core::PaneRegionSnapshot;
    use muxr_core::PaneRegionsSnapshot;
    use muxr_core::PaneScrollDirection;
    use muxr_core::RenderCell;
    use muxr_core::RenderRowSpan;
    use muxr_core::RenderUpdate;
    use muxr_core::ServerError;
    use muxr_core::ServerEvent;
    use muxr_transport::ClientConnection;
    use muxr_transport::ClientEventReader;
    use muxr_transport::ClientRequestWriter;
    use test_that::prelude::*;
    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::pane::split::PaneSplitAxis;
    use crate::server::test_helpers::server_config;
    use crate::server::test_helpers::session_paths;
    use crate::server::test_helpers::shell_cmd;
    use crate::server::test_helpers::shell_cmd_with_args;
    use crate::session::files::PRIVATE_SOCKET_MODE;

    // The full muxr-server suite spawns real PTYs and OS threads; on a loaded machine, server startup or a coalesced
    // render can exceed two seconds even when the product path is healthy. Keep the harness timeout above that noise.
    const SERVER_READY_TIMEOUT: Duration = Duration::from_secs(5);
    const TEST_CLIENT_HEARTBEAT_INTERVAL: Duration = Duration::from_millis(100);
    const TEST_CLIENT_HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(500);
    const TEST_CLIENT_WRITE_TIMEOUT: Duration = Duration::from_millis(500);

    type PaneRegionTuple = (String, u16, u16, u16, u16);

    struct AttachedTestClient {
        layout: LayoutSnapshot,
        pane_regions: PaneRegionsSnapshot,
        reader: ClientEventReader,
        writer: ClientRequestWriter,
    }

    #[test]
    fn test_serve_session_traced_when_started_adds_session_span_fields() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let mut config = crate::server::tests::server_config(tempdir.path(), "work")?;
        config.max_accepted_connections = Some(0);

        let log = crate::session::tracing::collect_test_log(&config.session, || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("failed to build muxr server test runtime")?
                .block_on(crate::server::tests::serve_session_traced(&config))?;

            Ok(())
        })?;

        assert_that!(log, contains_substring("kind=\"server_starting\""));
        assert_that!(log, contains_substring("session=work"));

        Ok(())
    }

    #[test]
    fn test_serve_when_started_creates_session_root_socket_and_pid() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            make_public_session_dirs(&paths)?;
            let handle = spawn_test_server(&session, &paths, 1);

            wait_for_path(&paths.socket)?;
            wait_for_path(&paths.layout)?;

            assert_that!(paths.root.is_dir(), eq(true));
            assert_that!(paths.panes.is_dir(), eq(true));
            assert_that!(paths.layout.exists(), eq(true));
            assert_that!(paths.socket.exists(), eq(true));
            assert_that!(paths.pid.exists(), eq(true));
            assert_session_state_is_private(&paths)?;

            attach_and_detach(&session, &paths).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_client_disconnects_accepts_future_attach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;
            drop(open_attached_client(&session, &paths).await?);
            tokio::time::sleep(Duration::from_millis(25)).await;

            attach_and_detach(&session, &paths).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_reattached_accepts_second_attach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;

            attach_and_detach(&session, &paths).await?;
            attach_and_detach(&session, &paths).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_attached_reports_current_layout_snapshot() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 1);

            wait_for_path(&paths.socket)?;
            let mut connection = connect_client(&paths).await?;
            connection.send_request(&attach_request(&session)?).await?;

            let Some(ServerEvent::Attached(attached)) = connection.recv_event().await? else {
                return Err(report!("Expected server attached response"));
            };

            assert_that!(attached.layout.active_tab().to_string(), eq("tab-1"));

            let Some(tab) = attached.layout.tabs().first() else {
                return Err(report!("Expected one tab in layout snapshot"));
            };

            assert_that!(tab.id().to_string(), eq("tab-1"));
            assert_that!(tab.active_pane().to_string(), eq("pane-1"));

            let Some(pane) = tab.panes().first() else {
                return Err(report!("Expected one pane in layout snapshot"));
            };

            assert_that!(pane.id.to_string(), eq("pane-1"));

            connection.send_request(&ClientRequest::Detach).await?;
            read_connection_until_detached(&mut connection).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_second_client_attaches_rejects_it() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;
            let mut first_client = open_attached_client(&session, &paths).await?;
            let mut second_client = connect_client(&paths).await?;

            second_client.send_request(&attach_request(&session)?).await?;

            let Some(ServerEvent::Error(error)) = second_client.recv_event().await? else {
                return Err(report!("Expected second attach rejection"));
            };

            assert_that!(error, eq(ServerError::ClientAlreadyAttached));

            first_client.writer.send_request(&ClientRequest::Detach).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_client_never_sends_attach_request_does_not_occupy_attach_slot() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;
            let idle_client = connect_client(&paths).await?;

            attach_and_detach(&session, &paths).await?;

            drop(idle_client);

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_pre_attach_handshake_errors_with_accepted_limit_joins_failed_task() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args("/bin/sh", &["-c", "sleep 2; exit 0"]),
            );

            wait_for_path(&paths.socket)?;

            let mut stream = tokio::net::UnixStream::connect(&paths.socket)
                .await
                .context("failed to connect raw muxr test socket")?;

            stream.write_all(&[0, 0, 0, 9]).await?;
            stream.write_all(b"MUXR-BINV").await?;
            drop(stream);

            let started_at = Instant::now();

            while !handle.is_finished() {
                if started_at.elapsed() > Duration::from_millis(800) {
                    let _cleanup_result = join_server_with_timeout(handle);

                    return Err(report!(
                        "Timed out waiting for muxr invalid-handshake task join before shell exit"
                    ));
                }

                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            let result = join_server(handle);

            assert_that!(result, err(anything()));
            assert_that!(paths.socket.exists(), eq(false));
            assert_that!(paths.pid.exists(), eq(false));

            Ok(())
        })
    }

    #[test]
    fn test_serve_when_pane_exit_and_client_failure_are_ready_persists_pane_exit() -> rootcause::Result<()> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let tempdir = tempfile::tempdir()?;
                let mut config = server_config(tempdir.path(), "work")?;
                let exit_trigger = tempdir.path().join("exit-pane");

                config.shell_cmd = shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        r#"while [ ! -e "$1" ]; do sleep 0.01; done; exit 7"#,
                        "muxr-test-pane-exit",
                        exit_trigger
                            .to_str()
                            .ok_or_else(|| report!("Test exit trigger path is not UTF-8"))?,
                    ],
                );

                prepare_session_dirs(&config.paths)?;
                let listener = ServerListener::bind(&config.paths.socket)?;
                let pane_exit_notify = Arc::new(Notify::new());
                let size = TerminalSize::new(80, 24)?;
                let runtime = SessionRuntime::spawn(&config, &size, Arc::clone(&pane_exit_notify))?;
                runtime.persist_metadata(&config.paths)?;

                // Register first so the test observes the pane exit before waking the server.
                let mut pane_exited = std::pin::pin!(pane_exit_notify.notified());

                assert_that!(pane_exited.as_mut().enable(), eq(false));

                let mut client_tasks = JoinSet::new();
                let client_task = client_tasks.spawn(async { Err(report!("Test client task failed")) });

                let mut server = std::pin::pin!(run_session_server(
                    &config,
                    &listener,
                    &pane_exit_notify,
                    runtime,
                    client_tasks
                ));

                // Park the server in its select, then make both events ready before polling it again.
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());

                assert_that!(server.as_mut().poll(&mut context).is_pending(), eq(true));

                fs::write(exit_trigger, b"exit")?;

                let result = tokio::time::timeout(SERVER_READY_TIMEOUT, async {
                    pane_exited.await;
                    pane_exit_notify.notify_one();

                    while !client_task.is_finished() {
                        tokio::task::yield_now().await;
                    }

                    server.await
                })
                .await
                .context("Timed out waiting for the pane exit and client task failure")?;

                let error = result.expect_err("Expected server to return the client task failure");

                assert_that!(error.to_string(), contains_substring("Test client task failed"));
                assert_final_layout_metadata(&config.paths, 7, "failed")
            })
    }

    #[test]
    fn test_serve_when_attached_client_does_not_answer_heartbeat_releases_slot() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;
            let mut stuck_client = connect_client(&paths).await?;
            stuck_client.send_request(&attach_request(&session)?).await?;

            tokio::time::sleep(
                TEST_CLIENT_HEARTBEAT_INTERVAL
                    + TEST_CLIENT_HEARTBEAT_TIMEOUT
                    + TEST_CLIENT_WRITE_TIMEOUT
                    + Duration::from_millis(100),
            )
            .await;

            let responsive_client = open_attached_client(&session, &paths).await?;
            detach_client(responsive_client).await?;

            drop(stuck_client);

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_ping_is_first_request_returns_pong_without_claiming_slot() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;
            let mut probe = connect_client(&paths).await?;
            probe.send_request(&ClientRequest::Ping).await?;

            assert_that!(probe.recv_event().await?, eq(Some(ServerEvent::Pong)));

            attach_and_detach(&session, &paths).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_delete_session_is_first_request_stops_server_and_removes_state() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server(&session, &paths, 2);

            wait_for_path(&paths.socket)?;
            wait_for_path(&paths.layout)?;
            let mut delete_client = connect_client(&paths).await?;

            delete_client.send_request(&ClientRequest::DeleteSession).await?;

            assert_that!(delete_client.recv_event().await?, eq(Some(ServerEvent::Deleted)));

            join_server_with_timeout(handle)?;

            assert_that!(paths.root.exists(), eq(false));
            assert_that!(paths.socket.exists(), eq(false));
            assert_that!(paths.pid.exists(), eq(false));

            Ok(())
        })
    }

    #[test]
    fn test_serve_when_delete_session_arrives_while_client_is_attached_removes_state() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, None, crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let _attached_client = open_attached_client(&session, &paths).await?;
            let mut delete_client = connect_client(&paths).await?;

            delete_client.send_request(&ClientRequest::DeleteSession).await?;

            assert_that!(delete_client.recv_event().await?, eq(Some(ServerEvent::Deleted)));

            join_server_with_timeout(handle)?;

            assert_that!(paths.root.exists(), eq(false));
            assert_that!(paths.socket.exists(), eq(false));
            assert_that!(paths.pid.exists(), eq(false));

            Ok(())
        })
    }

    #[rstest::rstest]
    #[case::cleanup_succeeds(false)]
    #[case::cleanup_fails(true)]
    fn test_serve_when_client_task_fails_during_delete_attempts_cleanup(
        #[case] block_cleanup: bool,
    ) -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let mut config = server_config(tempdir.path(), "work")?;
            config.shell_cmd = shell_cmd("/bin/cat");

            prepare_session_dirs(&config.paths)?;
            let listener = ServerListener::bind(&config.paths.socket)?;
            let pane_exit_notify = Arc::new(Notify::new());
            let size = TerminalSize::new(80, 24)?;
            let runtime = SessionRuntime::spawn(&config, &size, Arc::clone(&pane_exit_notify))?;
            runtime.persist_metadata(&config.paths)?;

            let (fail_task, failure) = tokio::sync::oneshot::channel();
            let mut client_tasks = JoinSet::new();

            client_tasks.spawn(async {
                failure.await?;

                Err(report!("Test client task failed during shutdown"))
            });

            let delete_request = async {
                let mut client = connect_client(&config.paths).await?;
                client.send_request(&ClientRequest::DeleteSession).await?;
                let event = client.recv_event().await?;

                if block_cleanup {
                    fs::rename(&config.paths.root, tempdir.path().join("session-backup"))?;
                    fs::write(&config.paths.root, b"file in place of session directory")?;
                }

                fail_task
                    .send(())
                    .map_err(|()| report!("Test task closed before delete acknowledgment"))?;

                Ok::<_, Report>(event)
            };

            let (server_result, event) = tokio::time::timeout(SERVER_READY_TIMEOUT, async {
                tokio::join!(
                    run_session_server(&config, &listener, &pane_exit_notify, runtime, client_tasks),
                    delete_request,
                )
            })
            .await
            .context("Timed out waiting for the delete request and client task failure")?;

            assert_that!(event?, eq(Some(ServerEvent::Deleted)));

            let error = server_result.expect_err("Expected the client task failure");

            assert_that!(
                error.to_string(),
                contains_substring("Test client task failed during shutdown")
            );
            assert_that!(config.paths.root.exists(), eq(block_cleanup));

            if block_cleanup {
                assert_that!(
                    error.to_string(),
                    contains_substring("failed to remove muxr session dir")
                );
            } else {
                assert_that!(config.paths.socket.exists(), eq(false));
            }

            Ok(())
        })
    }

    #[test]
    fn test_active_pane_session_metadata_when_active_pane_has_cwd_uses_active_pane_cwd() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let active_cwd = tempdir.path().to_string_lossy().into_owned();
        let config = crate::server::tests::server_config(tempdir.path(), "work")?;

        let initial = SessionMetadata {
            cwd: active_cwd.clone(),
            ..metadata("sh", 1)
        };

        let layout = SessionLayout::initial(&config.session, initial)?;

        let metadata = crate::server::tests::active_pane_session_metadata(&config, &layout)?;

        assert_that!(metadata.cwd, eq(active_cwd));

        Ok(())
    }

    #[test]
    fn test_layout_split_active_pane_when_active_pane_has_cwd_new_pane_inherits_active_pane_cwd()
    -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let active_cwd = tempdir.path().to_string_lossy().into_owned();
        let config = crate::server::tests::server_config(tempdir.path(), "work")?;

        let initial = SessionMetadata {
            cwd: active_cwd.clone(),
            ..metadata("sh", 1)
        };

        let mut layout = SessionLayout::initial(&config.session, initial)?;

        let pane_id = layout.split_active_pane(
            config.user_config.layout,
            crate::server::tests::active_pane_session_metadata(&config, &layout)?,
            PaneSplitAxis::Vertical,
        )?;

        let pane = layout
            .pane(pane_id)
            .ok_or_else(|| report!("Expected split pane to exist").attach(format!("pane_id={pane_id}")))?;

        assert_that!(pane.cwd, eq(active_cwd));

        Ok(())
    }

    #[test]
    fn test_layout_create_tab_when_active_pane_has_cwd_new_pane_inherits_active_pane_cwd() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let active_cwd = tempdir.path().to_string_lossy().into_owned();
        let config = crate::server::tests::server_config(tempdir.path(), "work")?;

        let initial = SessionMetadata {
            cwd: active_cwd.clone(),
            ..metadata("sh", 1)
        };

        let mut layout = SessionLayout::initial(&config.session, initial)?;

        let pane_id = layout.create_tab(&crate::server::tests::active_pane_session_metadata(&config, &layout)?)?;

        let pane = layout
            .pane(pane_id)
            .ok_or_else(|| report!("Expected tab pane to exist").attach(format!("pane_id={pane_id}")))?;

        assert_that!(pane.cwd, eq(active_cwd));

        Ok(())
    }

    #[test]
    fn test_serve_when_key_request_arrives_writes_raw_bytes_and_stays_attached() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('x'),
                    modifiers: ClientKeyModifiers::NONE,
                    raw_bytes: b"x\n".to_vec(),
                }))
                .await?;

            read_until_render_contains(&mut client, b"x").await?;
            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_kitty_key_request_arrives_for_kitty_pane_writes_csi_u_bytes() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "printf '\\033[>1uready\\n'; \
                         stty raw -echo; \
                         dd bs=1 count=7 2>/dev/null | od -An -tx1 -v; \
                         sleep 30",
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut client, b"ready").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Enter,
                    modifiers: ClientKeyModifiers::SHIFT,
                    raw_bytes: b"\x1b[13;2u".to_vec(),
                }))
                .await?;

            read_until_render_contains_hex_bytes(&mut client, &["1b", "5b", "31", "33", "3b", "32", "75"]).await?;
            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_scrollback_editor_key_arrives_opens_dump_and_restores_layout() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let mut user_config = MuxrConfig::new()?;

            user_config.scrollback.editor = muxr_config::ScrollbackEditorConfig {
                program: "/bin/sh",
                args: &["-c", "cat \"$1\"; sleep 30", "muxr-test-scrollback-editor"],
            };

            let handle = spawn_test_server_with_user_config(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd("/bin/cat"),
                user_config,
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"before-editor\n".to_vec()))
                .await
                .context("failed to send pre-editor input")?;

            read_until_render_contains(&mut client, b"before-editor").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('S'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bS".to_vec(),
                }))
                .await
                .context("failed to send open scrollback editor key")?;

            let editor_layout = read_until_layout(&mut client).await?;

            let editor_tab = editor_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected scrollback editor tab"))?;

            assert_that!(editor_tab.active_pane().to_string(), eq("pane-2"));
            assert_that!(
                editor_tab.panes().first().and_then(|p| p.cmd_label.as_deref()),
                eq(Some("scrollback"))
            );

            read_until_render_contains(&mut client, b"before-editor").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('W'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bW".to_vec(),
                }))
                .await
                .context("failed to send close scrollback editor key")?;

            let restored_layout = read_until_layout(&mut client).await?;

            let restored_tab = restored_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected restored tab"))?;

            assert_that!(restored_tab.active_pane().to_string(), eq("pane-1"));
            assert_that!(
                restored_tab.panes().first().and_then(|p| p.cmd_label.as_deref()),
                eq(None)
            );
            assert_layout_metadata_panes(&paths, &[1], 1)?;
            assert_that!(paths.panes.join("2").exists(), eq(false));

            drop(client);

            join_server_with_timeout(handle)
        })
    }

    #[test]
    fn test_serve_when_scrollback_editor_restores_sends_focus_events_to_reporting_pane() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let mut user_config = MuxrConfig::new()?;

            user_config.scrollback.editor = muxr_config::ScrollbackEditorConfig {
                program: "/bin/sh",
                args: &["-c", "cat \"$1\"; sleep 30", "muxr-test-scrollback-editor"],
            };

            let handle = spawn_test_server_with_user_config(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "printf '\\033[?1004hready\\n'; \
                         stty raw -echo; \
                         dd bs=3 count=2 2>/dev/null | od -An -tx1 -v; \
                         sleep 30",
                    ],
                ),
                user_config,
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut client, b"ready").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('S'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bS".to_vec(),
                }))
                .await?;

            let editor_layout = read_until_layout(&mut client).await?;

            let editor_tab = editor_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected scrollback editor tab"))?;

            assert_that!(editor_tab.active_pane().to_string(), eq("pane-2"));
            assert_that!(
                editor_tab.panes().first().and_then(|p| p.cmd_label.as_deref()),
                eq(Some("scrollback"))
            );

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('W'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bW".to_vec(),
                }))
                .await?;

            let restored_layout = read_until_layout(&mut client).await?;

            let restored_tab = restored_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected restored tab"))?;

            assert_that!(restored_tab.active_pane().to_string(), eq("pane-1"));
            assert_that!(
                restored_tab.panes().first().and_then(|p| p.cmd_label.as_deref()),
                eq(None)
            );

            read_until_render_contains_hex_bytes(&mut client, &["1b", "5b", "4f", "1b", "5b", "49"]).await?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_scrollback_editor_is_open_focus_pane_at_keeps_editor_active() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let mut user_config = MuxrConfig::new()?;

            user_config.scrollback.editor = muxr_config::ScrollbackEditorConfig {
                program: "/bin/sh",
                args: &[
                    "-c",
                    "cat \"$1\"; exec sed 's/^/editor:/'",
                    "muxr-test-scrollback-editor",
                ],
            };

            let handle = spawn_test_server_with_user_config(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd("/bin/cat"),
                user_config,
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            let split_layout = read_until_layout(&mut client).await?;

            let split_tab = split_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected split tab before scrollback editor"))?;

            assert_that!(split_tab.active_pane().to_string(), eq("pane-2"));

            client
                .writer
                .send_request(&ClientRequest::Input(b"before-editor\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"before-editor").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('S'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bS".to_vec(),
                }))
                .await?;

            let editor_layout = read_until_layout(&mut client).await?;

            let editor_tab = editor_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected scrollback editor tab"))?;

            assert_that!(editor_tab.active_pane().to_string(), eq("pane-3"));

            read_until_render_contains(&mut client, b"before-editor").await?;

            let editor_regions =
                read_until_pane_regions_matching(&mut client, "editor layout includes sibling pane", |regions| {
                    if regions
                        .regions()
                        .iter()
                        .any(|region| region.id().to_string() == "pane-1")
                        && regions
                            .regions()
                            .iter()
                            .any(|region| region.id().to_string() == "pane-3")
                    {
                        Ok(PaneRegionsMatch::Matched)
                    } else {
                        Ok(PaneRegionsMatch::Waiting)
                    }
                })
                .await?;

            client
                .writer
                .send_request(&ClientRequest::FocusPaneAt(pane_position(&editor_regions, "pane-1")?))
                .await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"after-focus\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"editor:after-focus").await?;

            drop(client);
            join_server_with_timeout(handle)?;

            assert_layout_metadata_panes(&paths, &[1, 2], 2)?;
            assert_that!(paths.panes.join("3").exists(), eq(false));

            Ok(())
        })
    }

    #[test]
    fn test_serve_when_scrollback_editor_process_exits_restores_original_pane() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let mut user_config = MuxrConfig::new()?;

            user_config.scrollback.editor = muxr_config::ScrollbackEditorConfig {
                program: "/bin/sh",
                args: &["-c", "cat \"$1\"; sleep 0.1; exit 7", "muxr-test-scrollback-editor"],
            };

            let handle = spawn_test_server_with_user_config(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd("/bin/cat"),
                user_config,
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"before-editor\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"before-editor").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('S'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bS".to_vec(),
                }))
                .await?;

            let editor_layout = read_until_layout(&mut client).await?;

            let editor_tab = editor_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected scrollback editor tab"))?;

            assert_that!(editor_tab.active_pane().to_string(), eq("pane-2"));
            assert_that!(
                editor_tab.panes().first().and_then(|p| p.cmd_label.as_deref()),
                eq(Some("scrollback"))
            );

            let restored_layout = read_until_layout(&mut client).await?;

            let restored_tab = restored_layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected restored tab after editor exit"))?;

            assert_that!(restored_tab.active_pane().to_string(), eq("pane-1"));
            assert_that!(
                restored_tab.panes().first().and_then(|p| p.cmd_label.as_deref()),
                eq(None)
            );
            assert_that!(
                restored_tab
                    .panes()
                    .iter()
                    .map(|pane| pane.id.to_string())
                    .collect::<Vec<_>>(),
                eq(vec!["pane-1"])
            );

            client
                .writer
                .send_request(&ClientRequest::Input(b"after-editor\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"after-editor").await?;

            assert_layout_metadata_panes(&paths, &[1], 1)?;
            assert_that!(paths.panes.join("2").exists(), eq(false));

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[rstest::rstest]
    #[case::plain(b"cd /\n")]
    #[case::osc_zero(b"cd /; printf '\\033]0;/tmp\\007'\n")]
    #[case::osc_two(b"cd /; printf '\\033]2;/tmp\\007'\n")]
    fn test_serve_when_shell_changes_directory_ignores_path_titles(#[case] input: &[u8]) -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/sh"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(input.to_vec()))
                .await?;

            let layout = read_until_sidebar_layout(&mut client).await?;

            let Some(tab) = layout.tabs().first() else {
                return Err(report!("Expected muxr test layout tab"));
            };

            let Some(pane) = tab.panes().first() else {
                return Err(report!("Expected muxr test layout pane"));
            };

            assert_that!(pane.cmd_label, eq(None));
            assert_that!(pane.cwd, eq("/"));

            let persisted = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Expected muxr layout metadata"))?;

            let pane = persisted
                .pane(PaneId::new(1)?)
                .ok_or_else(|| report!("Expected persisted muxr pane"))?;

            assert_that!(pane.cwd, eq("/"));

            client
                .writer
                .send_request(&ClientRequest::Input(b"exit\n".to_vec()))
                .await?;

            join_server_with_timeout(handle)
        })
    }

    #[test]
    fn test_serve_when_seed_command_exits_keeps_metadata_and_reattaches_to_idle_shell() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let mut config = server_config(tempdir.path(), "work")?;
            let seed = tempdir.path().join("seed.json");

            fs::write(
                &seed,
                r#"{"tabs":[{"cwd":"/","panes":[{"cmd":"/usr/bin/printf","args":["seed%s","ed"]}]}]}"#,
            )?;

            config.external_layout = Some(seed);
            config.max_accepted_connections = Some(2);
            let session = config.session.clone();
            let paths = config.paths.clone();

            let handle = thread::spawn(move || {
                prepare_session_dirs(&config.paths)?;

                runtime()?.block_on(serve_prepared_async(&config))
            });

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            // The marker is absent from the echoed input. Changing cwd then forces a sidebar
            // update even when the seed finished before the initial attachment.
            read_until_render_contains(&mut client, b"seeded").await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"cd /tmp\n".to_vec()))
                .await?;

            let idle = tokio::time::timeout(SERVER_READY_TIMEOUT, async {
                loop {
                    let layout = read_until_sidebar_layout(&mut client).await?;

                    if layout.tabs()[0].panes()[0].cwd != "/" {
                        return Ok::<_, rootcause::Report>(layout);
                    }
                }
            })
            .await??;

            detach_client(client).await?;

            let mut attached = open_attached_client(&session, &paths).await?;

            let saved = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Missing saved layout"))?;

            attached
                .writer
                .send_request(&ClientRequest::Input(b"exit\n".to_vec()))
                .await?;

            join_server_with_timeout(handle)?;

            let pane = saved
                .pane(PaneId::new(1)?)
                .ok_or_else(|| report!("Missing saved pane"))?;

            assert_that!(pane.cmd_label, eq("printf seed%s ed"));
            assert_that!(idle.tabs()[0].panes()[0].cmd_label, eq(None));
            assert_that!(attached.layout.tabs()[0].panes()[0].cmd_label, eq(None));

            Ok(())
        })
    }

    #[test]
    fn test_serve_when_foreground_command_stops_clears_label_and_resamples_on_attach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = session_paths(tempdir.path(), "work")?;
            let handle = spawn_test_server_with_shell(&session, &paths, Some(2), shell_cmd("/bin/sh"));
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"sleep 10\n".to_vec()))
                .await?;

            let running = read_until_sidebar_layout(&mut client).await?;
            detach_client(client).await?;
            let mut attached = open_attached_client(&session, &paths).await?;
            let resumed = attached.layout.clone();

            attached
                .writer
                .send_request(&ClientRequest::Input(b"\x03\n".to_vec()))
                .await?;

            let idle = read_until_sidebar_layout(&mut attached).await?;

            attached
                .writer
                .send_request(&ClientRequest::Input(b"exit\n".to_vec()))
                .await?;

            join_server_with_timeout(handle)?;

            for (snapshot, expected) in [(&running, Some("sleep")), (&resumed, Some("sleep")), (&idle, None)] {
                let pane = snapshot
                    .tabs()
                    .first()
                    .and_then(|tab| tab.panes().first())
                    .ok_or_else(|| report!("Missing test pane"))?;

                assert_that!(pane.cmd_label.as_deref(), eq(expected));
                assert_that!(pane.tracked_process_state, eq(muxr_core::TrackedProcessState::None));
            }

            Ok(())
        })
    }

    #[test]
    fn test_serve_when_cwd_save_fails_detaches_and_retries_on_attach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = session_paths(tempdir.path(), "work")?;
            let shell = shell_cmd_with_args("/bin/sh", &["-c", "read -r go && cd / && echo cwdready; sleep 4"]);
            let handle = spawn_test_server_with_shell(&session, &paths, Some(2), shell);
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            // A directory in place of the file also fails for users who can bypass permission checks.
            let previous = paths.root.join("previous.json");
            fs::rename(&paths.layout, &previous)?;
            fs::create_dir(&paths.layout)?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"go\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"cwdready").await?;

            detach_client(client).await?;
            fs::remove_dir(&paths.layout)?;
            fs::rename(previous, &paths.layout)?;
            let attached = open_attached_client(&session, &paths).await?;

            let saved = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Missing saved layout"))?;

            let pane = saved
                .pane(PaneId::new(1)?)
                .ok_or_else(|| report!("Missing saved pane"))?;

            assert_that!(pane.cwd, eq("/"));

            detach_client(attached).await?;

            join_server_with_timeout(handle)
        })
    }

    #[test]
    fn test_serve_when_cd_is_delayed_and_silent_refreshes_cwd() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = session_paths(tempdir.path(), "work")?;
            let shell = shell_cmd_with_args("/bin/sh", &["-c", "read -r go && sleep 0.2 && cd / && sleep 4"]);
            let handle = spawn_test_server_with_shell(&session, &paths, Some(1), shell);
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"go\n".to_vec()))
                .await?;

            let layout = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let layout = read_until_sidebar_layout(&mut client).await?;

                    if layout
                        .tabs()
                        .iter()
                        .flat_map(muxr_core::TabSnapshot::panes)
                        .any(|pane| pane.cwd == "/")
                    {
                        return Ok::<_, rootcause::Report>(layout);
                    }
                }
            })
            .await??;

            let saved = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Missing saved layout"))?;

            let pane = saved
                .pane(PaneId::new(1)?)
                .ok_or_else(|| report!("Missing saved pane"))?;

            assert_that!(pane.cwd, eq("/"));
            assert_that!(layout.tabs().len(), eq(1));

            detach_client(client).await?;

            join_server_with_timeout(handle)
        })
    }

    #[test]
    fn test_serve_when_detaching_after_cd_saves_new_directory() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let shell = crate::server::tests::shell_cmd_with_args(
                "/bin/sh",
                &["-c", "read -r go && cd / && echo cwdready; sleep 2"],
            );

            let handle = spawn_test_server_with_shell(&session, &paths, Some(1), shell);
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"go\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"cwdready").await?;

            detach_client(client).await?;

            let saved = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Missing saved layout"))?;

            let pane = saved
                .pane(PaneId::new(1)?)
                .ok_or_else(|| report!("Missing saved pane"))?;

            assert_that!(pane.cwd, eq("/"));

            join_server_with_timeout(handle)
        })
    }

    #[rstest::rstest]
    #[case::split(shift_alt_request('V'))]
    #[case::tab(shift_alt_request('E'))]
    #[case::scrollback(shift_alt_request('S'))]
    #[case::file_link(ClientRequest::OpenFile {
        pane_id: PaneId::new(1)?,
        path: "/tmp/example".to_owned(),
        line: None,
        column: None,
    })]
    fn test_serve_when_inherited_cwd_is_deleted_keeps_original_shell(
        #[case] request: ClientRequest,
    ) -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = session_paths(tempdir.path(), "work")?;
            let cwd = tempdir.path().canonicalize()?.join("project");
            fs::create_dir(&cwd)?;

            let shell = shell_cmd_with_args(
                "/bin/sh",
                &[
                    "-c",
                    r#"read -r go && cd "$1" && echo ready && read -r recover && cd / && echo recovered; sleep 3"#,
                    "shell",
                    &cwd.to_string_lossy(),
                ],
            );

            let handle = spawn_test_server_with_shell(&session, &paths, Some(1), shell);
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"go\n".to_vec()))
                .await?;

            let before = read_until_sidebar_layout(&mut client).await?;
            let pane_id = PaneId::new(1)?;

            let mut saved = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Missing saved layout"))?;

            let pane = saved
                .pane_mut(pane_id)
                .ok_or_else(|| report!("Missing original pane"))?;

            assert_that!(Path::new(&pane.cwd), eq(cwd.as_path()));

            fs::remove_dir(&cwd)?;

            client.writer.send_request(&request).await?;
            let rejected = read_until_layout(&mut client).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"continue\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"recovered").await?;
            detach_client(client).await?;
            let after = crate::state::persisted::load_metadata(&paths, &session)?;
            join_server_with_timeout(handle)?;

            pane.cwd = "/".to_owned();

            assert_that!(rejected, eq(before));
            assert_that!(after, eq(Some(saved)));

            Ok(())
        })
    }

    #[rstest::rstest]
    #[case::split('V')]
    #[case::tab('E')]
    fn test_serve_when_shell_sets_unrelated_path_titles_inherits_shell_cwd(#[case] key: char) -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let shell = shell_cmd_with_args(
                "/bin/sh",
                &[
                    "-c",
                    r"read -r go && cd / && printf '\033]0;/tmp\007\033]2;/tmp\007cwdready\n'; sleep 2",
                ],
            );

            let handle = spawn_test_server_with_shell(&session, &paths, Some(1), shell);
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"go\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"cwdready").await?;

            client.writer.send_request(&shift_alt_request(key)).await?;
            let layout = read_until_layout(&mut client).await?;

            let cwds = layout
                .tabs()
                .iter()
                .flat_map(muxr_core::TabSnapshot::panes)
                .map(|pane| pane.cwd.as_str())
                .collect::<Vec<_>>();

            assert_that!(cwds, eq(vec!["/", "/"]));

            detach_client(client).await?;

            join_server_with_timeout(handle)
        })
    }

    #[test]
    fn test_serve_when_create_tab_key_arrives_sends_layout_and_persists_metadata() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('E'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bE".to_vec(),
                }))
                .await?;

            let layout = read_until_layout(&mut client).await?;

            assert_that!(layout.active_tab().to_string(), eq("tab-2"));
            assert_that!(
                layout.tabs().iter().map(|tab| tab.id().to_string()).collect::<Vec<_>>(),
                eq(vec!["tab-1", "tab-2"])
            );

            assert_layout_metadata_tabs(&paths, &[1, 2], 2)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_tab_focus_changes_sends_focus_events_to_reporting_pane() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "printf '\\033[?1004hready\\n'; stty raw -echo; dd bs=3 count=2 2>/dev/null | od -An -tx1 -v; sleep 30",
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut client, b"ready").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('E'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bE".to_vec(),
                }))
                .await?;

            let created_layout = read_until_layout(&mut client).await?;

            assert_that!(created_layout.active_tab().to_string(), eq("tab-2"));

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('P'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bP".to_vec(),
                }))
                .await?;

            let focused_layout = read_until_layout(&mut client).await?;

            assert_that!(focused_layout.active_tab().to_string(), eq("tab-1"));

            read_until_render_contains_hex_bytes(
                &mut client,
                &["1b", "5b", "4f", "1b", "5b", "49"],
            )
            .await?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_layout_metadata_exists_restores_tab_order_on_attach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let config = crate::server::tests::server_config(tempdir.path(), "work")?;
            fs::create_dir_all(&config.paths.root)?;
            let mut layout = SessionLayout::initial(&config.session, metadata("sh", 1))?;
            layout.create_tab(&metadata("sh", 2))?;
            crate::state::persisted::write_metadata(&config.paths, &layout)?;
            let paths = config.paths.clone();
            let session = config.session.clone();

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let client = open_attached_client(&session, &paths).await?;

            assert_that!(client.layout.active_tab().to_string(), eq("tab-2"));
            assert_that!(
                client
                    .layout
                    .tabs()
                    .iter()
                    .map(|tab| tab.id().to_string())
                    .collect::<Vec<_>>(),
                eq(vec!["tab-1", "tab-2"])
            );

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_split_pane_key_arrives_sends_layout_and_routes_input_to_new_pane() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            let layout = read_until_layout(&mut client).await?;

            let tab = layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected tab after split"))?;

            assert_that!(tab.active_pane().to_string(), eq("pane-2"));
            assert_that!(
                tab.panes().iter().map(|pane| pane.id.to_string()).collect::<Vec<_>>(),
                eq(vec!["pane-1", "pane-2"])
            );

            client
                .writer
                .send_request(&ClientRequest::Input(b"new-pane\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"new-pane").await?;

            assert_layout_metadata_panes(&paths, &[1, 2], 2)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_attached_non_final_pane_exits_reaps_pane_and_keeps_client_attached() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/sh"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            drop(read_until_layout(&mut client).await?);

            client
                .writer
                .send_request(&ClientRequest::Input(b"exit 7\n".to_vec()))
                .await?;

            let layout = read_until_layout(&mut client).await?;

            let tab = layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected tab after pane exit"))?;

            assert_that!(tab.active_pane().to_string(), eq("pane-1"));
            assert_that!(
                tab.panes().iter().map(|pane| pane.id.to_string()).collect::<Vec<_>>(),
                eq(vec!["pane-1"])
            );

            client
                .writer
                .send_request(&ClientRequest::Input(b"printf survivor\\n\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"survivor").await?;

            assert_layout_metadata_panes(&paths, &[1], 1)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_inactive_tab_pane_exits_reaps_hidden_pane_and_keeps_client_attached() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let first_cwd = tempdir.path().join("pane-1-cwd");
            let second_cwd = tempdir.path().join("pane-2-cwd");
            let trigger_path = tempdir.path().join("exit-pane-1");
            fs::create_dir_all(&first_cwd)?;
            fs::create_dir_all(&second_cwd)?;
            fs::create_dir_all(&paths.root)?;
            let first_cwd = fs::canonicalize(first_cwd)?;
            let second_cwd = fs::canonicalize(second_cwd)?;

            let mut layout = SessionLayout::initial(
                &session,
                SessionMetadata {
                    cmd_label: "sh".to_owned(),
                    cwd: first_cwd.to_string_lossy().into_owned(),
                    started_at: 1,
                },
            )?;

            let active_pane = layout.create_tab(&SessionMetadata {
                cmd_label: "sh".to_owned(),
                cwd: second_cwd.to_string_lossy().into_owned(),
                started_at: 2,
            })?;

            assert_that!(active_pane, eq(PaneId::new(2)?));

            crate::state::persisted::write_metadata(&paths, &layout)?;

            let first_cwd = first_cwd.to_string_lossy().into_owned();
            let second_cwd = second_cwd.to_string_lossy().into_owned();
            let trigger_path = trigger_path.to_string_lossy().into_owned();

            let shell_script = "\
                current_dir=$(pwd -P); \
                if [ \"$current_dir\" = \"$1\" ]; then \
                    while [ ! -e \"$3\" ]; do sleep 0.01; done; \
                    exit 7; \
                elif [ \"$current_dir\" = \"$2\" ]; then \
                    exec cat; \
                fi; \
                exit 99";

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        shell_script,
                        "muxr-test-inactive-exit",
                        first_cwd.as_str(),
                        second_cwd.as_str(),
                        trigger_path.as_str(),
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            assert_that!(client.layout.active_tab().to_string(), eq("tab-2"));

            fs::write(&trigger_path, b"exit")?;
            let layout = read_until_layout(&mut client).await?;

            assert_that!(layout.active_tab().to_string(), eq("tab-2"));
            assert_that!(
                layout.tabs().iter().map(|tab| tab.id().to_string()).collect::<Vec<_>>(),
                eq(vec!["tab-2"])
            );

            let tab = layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected tab after inactive pane exit"))?;

            assert_that!(tab.active_pane().to_string(), eq("pane-2"));
            assert_that!(
                tab.panes().iter().map(|pane| pane.id.to_string()).collect::<Vec<_>>(),
                eq(vec!["pane-2"])
            );

            client
                .writer
                .send_request(&ClientRequest::Input(b"survivor\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"survivor").await?;

            assert_layout_metadata_tabs(&paths, &[2], 2)?;
            assert_layout_metadata_panes(&paths, &[2], 2)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_detached_inactive_tab_pane_exits_reaps_hidden_pane_before_attach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;
            let first_cwd = tempdir.path().join("pane-1-cwd");
            let second_cwd = tempdir.path().join("pane-2-cwd");
            let trigger_path = tempdir.path().join("exit-pane-1");
            fs::create_dir_all(&first_cwd)?;
            fs::create_dir_all(&second_cwd)?;
            fs::create_dir_all(&paths.root)?;
            let first_cwd = fs::canonicalize(first_cwd)?;
            let second_cwd = fs::canonicalize(second_cwd)?;

            let mut layout = SessionLayout::initial(
                &session,
                SessionMetadata {
                    cmd_label: "sh".to_owned(),
                    cwd: first_cwd.to_string_lossy().into_owned(),
                    started_at: 1,
                },
            )?;

            let active_pane = layout.create_tab(&SessionMetadata {
                cmd_label: "sh".to_owned(),
                cwd: second_cwd.to_string_lossy().into_owned(),
                started_at: 2,
            })?;

            assert_that!(active_pane, eq(PaneId::new(2)?));

            crate::state::persisted::write_metadata(&paths, &layout)?;

            let first_cwd = first_cwd.to_string_lossy().into_owned();
            let second_cwd = second_cwd.to_string_lossy().into_owned();
            let trigger_path = trigger_path.to_string_lossy().into_owned();

            let shell_script = "\
                current_dir=$(pwd -P); \
                if [ \"$current_dir\" = \"$1\" ]; then \
                    while [ ! -e \"$3\" ]; do sleep 0.01; done; \
                    exit 7; \
                elif [ \"$current_dir\" = \"$2\" ]; then \
                    exec cat; \
                fi; \
                exit 99";

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        shell_script,
                        "muxr-test-detached-inactive-exit",
                        first_cwd.as_str(),
                        second_cwd.as_str(),
                        trigger_path.as_str(),
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            fs::write(&trigger_path, b"exit")?;
            let started_at = Instant::now();

            loop {
                let layout = read_test_layout_during_reap(&paths, started_at).await?;

                let Some(tabs) = layout["tabs"].as_array() else {
                    return Err(report!("Test layout tabs are missing"));
                };

                let actual_tabs = tabs
                    .iter()
                    .map(|tab| {
                        tab["id"]
                            .as_u64()
                            .ok_or_else(|| report!("Test layout tab id is missing"))
                    })
                    .collect::<rootcause::Result<Vec<_>>>()?;

                let actual_panes = json_pane_tree_pane_ids(&layout["tabs"][0]["pane_tree"])?;

                if layout["active_tab"].as_u64() == Some(2)
                    && layout["tabs"][0]["active_pane"].as_u64() == Some(2)
                    && actual_tabs == vec![2]
                    && actual_panes == vec![2]
                {
                    break;
                }

                if started_at.elapsed() > SERVER_READY_TIMEOUT {
                    return Err(report!("Timed out waiting for muxr detached pane reap").attach(layout.to_string()));
                }

                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            let client = open_attached_client(&session, &paths).await?;

            assert_that!(client.layout.active_tab().to_string(), eq("tab-2"));

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_no_button_mouse_motion_arrives_does_not_focus_hovered_pane() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            drop(read_until_layout(&mut client).await?);

            client
                .writer
                .send_request(&ClientRequest::Mouse(ClientMouseEvent {
                    button: 35,
                    phase: muxr_core::ClientMouseEventPhase::Press,
                    position: muxr_core::ClientMousePosition { row: 0, col: 0 },
                }))
                .await?;

            client
                .writer
                .send_request(&ClientRequest::Input(b"still-pane-2\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"still-pane-2").await?;

            assert_layout_metadata_panes(&paths, &[1, 2], 2)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_wheel_over_inactive_plain_pane_scrolls_pointed_history_without_focus_change()
    -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "i=0; while [ $i -lt 80 ]; do printf 'line-%02d\\n' \"$i\"; i=$((i + 1)); done; sleep 30",
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut client, b"line-79").await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            let layout = read_until_layout(&mut client).await?;

            let tab = layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected tab after split"))?;

            assert_that!(tab.active_pane().to_string(), eq("pane-2"));

            read_until_render_contains(&mut client, b"line-79").await?;

            let ready_regions =
                read_until_pane_regions_matching(&mut client, "both panes have scrollback", |regions| {
                    both_panes_have_scrollback(regions)
                })
                .await?;

            let pane_1_position = pane_position(&ready_regions, "pane-1")?;
            let pane_2_position = pane_position(&ready_regions, "pane-2")?;

            // Mouse-wheel history scroll has no protocol ack. Bottom both panes through the acknowledged line-scroll
            // path, then force a rendered baseline so stale setup metadata cannot satisfy the wheel assertion. The
            // follow-up down-scroll still proves only the pointed pane's scrollback moved.
            scroll_pane_line_until_noop(
                &mut client,
                pane_1_position,
                PaneScrollDirection::Down,
                "pane-1 bottomed before wheel",
            )
            .await?;

            scroll_pane_line_until_noop(
                &mut client,
                pane_2_position,
                PaneScrollDirection::Down,
                "pane-2 bottomed before wheel",
            )
            .await?;

            client.writer.send_request(&ClientRequest::RenderResync).await?;
            drop(read_until_layout(&mut client).await?);

            let bottom_regions =
                read_next_pane_regions_matching(&mut client, "both panes rendered at bottom before wheel", |regions| {
                    pane_region(regions, "pane-1")?;
                    pane_region(regions, "pane-2")?;

                    Ok(PaneRegionsMatch::Matched)
                })
                .await?;

            let pane_1_before_wheel = pane_region(&bottom_regions, "pane-1")?.visible_top_row();
            let pane_2_before_wheel = pane_region(&bottom_regions, "pane-2")?.visible_top_row();

            client
                .writer
                .send_request(&ClientRequest::Mouse(ClientMouseEvent {
                    button: 64,
                    phase: muxr_core::ClientMouseEventPhase::Press,
                    position: pane_1_position,
                }))
                .await?;

            read_next_pane_regions_matching(
                &mut client,
                &format!(
                    "wheel render moved only the pointed pane; expected pane-1<{pane_1_before_wheel}, pane-2={pane_2_before_wheel}"
                ),
                |regions| {
                    pointed_pane_wheel_moved_only(regions, pane_1_before_wheel, pane_2_before_wheel)
                },
            )
            .await?;

            assert_that!(self::scroll_pane_line(&mut client, pane_1_position, PaneScrollDirection::Down).await?, eq(PaneScrollLineStep::Moved));
            assert_that!(self::scroll_pane_line(&mut client, pane_2_position, PaneScrollDirection::Down).await?, eq(PaneScrollLineStep::Noop));
            assert_layout_metadata_panes(&paths, &[1, 2], 2)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_selection_line_scroll_cannot_move_sends_noop_scroll_result() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            let position = ClientMousePosition { row: 0, col: 0 };

            client
                .writer
                .send_request(&ClientRequest::ScrollPaneLineAt {
                    position,
                    direction: PaneScrollDirection::Down,
                })
                .await?;

            assert_that!(
                self::read_until_scroll_pane_line_result(&mut client).await?,
                eq((
                    position,
                    PaneScrollDirection::Down,
                    muxr_core::PaneScrollLineMove::Unchanged,
                ))
            );

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_wheel_over_app_mouse_pane_forwards_mouse_bytes_to_pty() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "printf '\\033[?1002h\\033[?1006hready\\n'; \
                         stty raw -echo; \
                         dd bs=1 count=10 2>/dev/null | od -An -tx1 -v; \
                         sleep 30",
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut client, b"ready").await?;

            let regions = read_until_pane_regions_matching(&mut client, "app mouse mode enabled", |regions| {
                if pane_region(regions, "pane-1")?.mouse_mode() == muxr_core::PaneMouseMode::ButtonMotion {
                    Ok(PaneRegionsMatch::Matched)
                } else {
                    Ok(PaneRegionsMatch::Waiting)
                }
            })
            .await?;

            client
                .writer
                .send_request(&ClientRequest::Mouse(ClientMouseEvent {
                    button: 64,
                    phase: muxr_core::ClientMouseEventPhase::Press,
                    position: pane_position(&regions, "pane-1")?,
                }))
                .await?;

            read_until_render_contains_hex_bytes(
                &mut client,
                &["1b", "5b", "3c", "36", "34", "3b", "31", "3b", "31", "4d"],
            )
            .await?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_wheel_over_alternate_screen_without_mouse_protocol_sends_faux_scroll_input()
    -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "printf '\\033[?1049hready\\n'; \
                         stty raw -echo; \
                         dd bs=1 count=9 2>/dev/null | od -An -tx1 -v; \
                         sleep 30",
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut client, b"ready").await?;

            client
                .writer
                .send_request(&ClientRequest::Mouse(ClientMouseEvent {
                    button: 64,
                    phase: muxr_core::ClientMouseEventPhase::Press,
                    position: pane_position(&client.pane_regions, "pane-1")?,
                }))
                .await?;

            read_until_render_contains_hex_bytes(&mut client, &["1b", "5b", "41", "1b", "5b", "41", "1b", "5b", "41"])
                .await?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_close_pane_key_arrives_removes_active_pane_and_keeps_remaining_pty() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            drop(read_until_layout(&mut client).await?);

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('W'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bW".to_vec(),
                }))
                .await?;

            let layout = read_until_layout(&mut client).await?;

            let tab = layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected tab after close"))?;

            assert_that!(tab.active_pane().to_string(), eq("pane-1"));
            assert_that!(
                tab.panes().iter().map(|pane| pane.id.to_string()).collect::<Vec<_>>(),
                eq(vec!["pane-1"])
            );

            client
                .writer
                .send_request(&ClientRequest::Input(b"remaining\n".to_vec()))
                .await?;

            read_until_render_contains(&mut client, b"remaining").await?;

            assert_layout_metadata_panes(&paths, &[1], 1)?;

            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_final_pane_is_closed_persists_and_exits() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

        let handle =
            spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

        runtime()?.block_on(async {
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('W'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bW".to_vec(),
                }))
                .await?;

            read_client_until_detached(&mut client).await?;
            drop(client);

            Ok::<(), rootcause::Report>(())
        })?;

        join_server_with_timeout(handle)?;

        assert_that!(paths.socket.exists(), eq(false));
        assert_that!(paths.pid.exists(), eq(false));
        assert_final_closed_layout_metadata(&paths)?;

        Ok(())
    }

    #[test]
    fn test_serve_resize_mode_sequence_resizes_and_escape_exits_mode() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle =
                spawn_test_server_with_shell(&session, &paths, Some(1), crate::server::tests::shell_cmd("/bin/cat"));

            let size = TerminalSize::new(80, 24)?;

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('V'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bV".to_vec(),
                }))
                .await?;

            drop(read_until_layout(&mut client).await?);

            let before_resize = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Expected muxr layout metadata to load before resize"))?;

            let before_regions = layout_active_tab_pane_regions(&before_resize, &size)?;

            assert_that!(
                before_regions.iter().map(|(id, ..)| id.as_str()).collect::<Vec<_>>(),
                eq(vec!["pane-1", "pane-2"])
            );

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('R'),
                    modifiers: ClientKeyModifiers::SHIFT_ALT,
                    raw_bytes: b"\x1bR".to_vec(),
                }))
                .await?;

            drop(read_until_layout(&mut client).await?);

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('h'),
                    modifiers: ClientKeyModifiers::NONE,
                    raw_bytes: b"h".to_vec(),
                }))
                .await?;

            let layout = read_until_layout(&mut client).await?;

            let tab = layout
                .tabs()
                .first()
                .ok_or_else(|| report!("Expected tab after resize"))?;

            assert_that!(tab.active_pane().to_string(), eq("pane-2"));
            assert_that!(
                tab.panes().iter().map(|pane| pane.id.to_string()).collect::<Vec<_>>(),
                eq(vec!["pane-1", "pane-2"])
            );

            let persisted = crate::state::persisted::load_metadata(&paths, &session)?
                .ok_or_else(|| report!("Expected muxr layout metadata to load"))?;

            let after_regions = layout_active_tab_pane_regions(&persisted, &size)?;

            assert_that!(
                after_regions.iter().map(|(id, ..)| id.as_str()).collect::<Vec<_>>(),
                eq(vec!["pane-1", "pane-2"])
            );

            let before_first = &before_regions[0];
            let before_second = &before_regions[1];
            let after_first = &after_regions[0];
            let after_second = &after_regions[1];

            assert_that!(
                (after_first.1, after_first.2, after_first.4),
                eq((before_first.1, before_first.2, before_first.4))
            );
            assert_that!((after_second.2, after_second.4), eq((before_second.2, before_second.4)));
            assert_that!(after_first.3, lt(before_first.3));
            assert_that!(after_second.3, gt(before_second.3));
            assert_that!(after_second.1, eq(after_first.1 + after_first.3 + 1));

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Esc,
                    modifiers: ClientKeyModifiers::NONE,
                    raw_bytes: b"\x1b".to_vec(),
                }))
                .await?;

            client
                .writer
                .send_request(&ClientRequest::Key(ClientKey {
                    code: ClientKeyCode::Char('x'),
                    modifiers: ClientKeyModifiers::NONE,
                    raw_bytes: b"x\n".to_vec(),
                }))
                .await?;

            read_until_render_contains(&mut client, b"x").await?;
            detach_client(client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_shell_outputs_while_detached_replays_output_on_reattach() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(2),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &["-c", "printf first; sleep 1; cd /; printf second; sleep 30"],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut first_client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut first_client, b"first").await?;
            detach_client(first_client).await?;

            tokio::time::sleep(Duration::from_millis(1200)).await;

            let mut second_client = open_attached_client(&session, &paths).await?;
            read_until_render_contains(&mut second_client, b"second").await?;

            let pane = second_client
                .layout
                .tabs()
                .first()
                .and_then(|tab| tab.panes().first())
                .ok_or_else(|| report!("Missing reattached pane"))?;

            assert_that!(pane.cwd, eq("/"));

            detach_client(second_client).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_client_floods_input_still_sends_output() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            // Wait for the first replenished batch, then keep the flood running past the heartbeat timeout.
            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &["-c", "read -r trigger && sleep 1 && printf ready; sleep 30"],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;

            let read_result = tokio::time::timeout(SERVER_READY_TIMEOUT, flood_input_until_ready(&mut client)).await;
            drop(client);
            let join_result = join_server_with_timeout(handle);

            read_result.context("Timed out waiting for muxr rendered pty output")??;

            join_result
        })
    }

    #[test]
    fn test_serve_when_shell_floods_output_still_detaches() -> rootcause::Result<()> {
        runtime()?.block_on(async {
            let tempdir = tempfile::tempdir()?;
            let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

            let handle = spawn_test_server_with_shell(
                &session,
                &paths,
                Some(1),
                // Keep the flood bounded so parallel test runs do not starve the detach path; the payload is still
                // large enough to leave PTY output queued while detach is requested.
                crate::server::tests::shell_cmd_with_args(
                    "/bin/sh",
                    &[
                        "-c",
                        "i=0; while [ $i -lt 65536 ]; do printf xxxxxxxxxxxxxxxx; i=$((i + 1)); done; sleep 30",
                    ],
                ),
            );

            wait_for_path(&paths.socket)?;
            let mut connection = connect_client(&paths).await?;
            connection.send_request(&attach_request(&session)?).await?;

            let Some(ServerEvent::Attached(_)) = connection.recv_event().await? else {
                return Err(report!("Expected server attached response"));
            };

            read_connection_until_render_contains(&mut connection, b"x").await?;
            connection.send_request(&ClientRequest::Detach).await?;
            read_connection_until_detached(&mut connection).await?;

            join_server(handle)
        })
    }

    #[test]
    fn test_serve_when_shell_exits_removes_socket_and_pid() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

        let handle = spawn_test_server_with_shell(
            &session,
            &paths,
            None,
            crate::server::tests::shell_cmd_with_args("/bin/sh", &["-c", "printf done"]),
        );

        join_server_with_timeout(handle)?;

        assert_that!(paths.socket.exists(), eq(false));
        assert_that!(paths.pid.exists(), eq(false));
        assert_final_layout_metadata(&paths, 0, "succeeded")?;

        Ok(())
    }

    #[test]
    fn test_serve_when_attached_shell_exits_removes_socket_and_pid() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

        let handle = spawn_test_server_with_shell(
            &session,
            &paths,
            Some(1),
            crate::server::tests::shell_cmd_with_args("/bin/sh", &["-c", "sleep 0.5; exit 7"]),
        );

        runtime()?.block_on(async {
            wait_for_path(&paths.socket)?;
            let mut client = open_attached_client(&session, &paths).await?;
            let started_at = Instant::now();

            loop {
                if started_at.elapsed() > SERVER_READY_TIMEOUT {
                    return Err(report!("Timed out waiting for muxr attached shell exit"));
                }

                let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                    Ok(Ok(Some(event))) => event,
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => return Err(error),
                    Err(_) => continue,
                };

                match event {
                    ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                    ServerEvent::Error(error) => {
                        return Err(report!("Test server returned error").attach(format!("{error:?}")));
                    }
                    ServerEvent::Detached => break,
                    ServerEvent::Attached(_)
                    | ServerEvent::Deleted
                    | ServerEvent::Pong
                    | ServerEvent::Layout(_)
                    | ServerEvent::SidebarLayout(_)
                    | ServerEvent::PaneRegions(_)
                    | ServerEvent::Render(_)
                    | ServerEvent::ScrollPaneLineResult { .. } => {}
                }
            }

            Ok::<(), rootcause::Report>(())
        })?;

        join_server_with_timeout(handle)?;

        assert_that!(paths.socket.exists(), eq(false));
        assert_that!(paths.pid.exists(), eq(false));
        assert_final_layout_metadata(&paths, 7, "failed")?;

        Ok(())
    }

    #[test]
    fn test_serve_when_shell_exits_with_error_persists_exit_status() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

        let handle = spawn_test_server_with_shell(
            &session,
            &paths,
            None,
            crate::server::tests::shell_cmd_with_args("/bin/sh", &["-c", "exit 7"]),
        );

        join_server_with_timeout(handle)?;

        assert_final_layout_metadata(&paths, 7, "failed")?;

        Ok(())
    }

    #[test]
    fn test_serve_when_startup_fails_after_bind_removes_socket_and_pid() -> rootcause::Result<()> {
        let tempdir = tempfile::tempdir()?;
        let (session, paths) = crate::server::tests::session_paths(tempdir.path(), "work")?;

        let config = ServerConfig {
            client_heartbeat_interval: TEST_CLIENT_HEARTBEAT_INTERVAL,
            client_heartbeat_timeout: TEST_CLIENT_HEARTBEAT_TIMEOUT,
            client_write_timeout: TEST_CLIENT_WRITE_TIMEOUT,
            external_layout: None,
            user_config: Arc::new(MuxrConfig::new()?),
            session,
            paths: paths.clone(),
            max_accepted_connections: None,
            shell_cmd: crate::server::tests::shell_cmd("/bin/muxr-missing-shell"),
        };

        let result = tokio::runtime::Runtime::new()
            .context("failed to build muxr tokio runtime")?
            .block_on(async {
                prepare_session_dirs(&config.paths)?;

                crate::server::tests::serve_prepared_async(&config).await
            });

        assert_that!(result, err(anything()));
        assert_that!(paths.socket.exists(), eq(false));
        assert_that!(paths.pid.exists(), eq(false));

        Ok(())
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum PaneRegionsMatch {
        Matched,
        Waiting,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum PaneScrollLineStep {
        Moved,
        Noop,
    }

    fn shift_alt_request(key: char) -> ClientRequest {
        ClientRequest::Key(ClientKey {
            code: ClientKeyCode::Char(key),
            modifiers: ClientKeyModifiers::SHIFT_ALT,
            raw_bytes: format!("\x1b{key}").into_bytes(),
        })
    }

    fn spawn_test_server(
        session: &SessionName,
        paths: &SessionPaths,
        max_accepted_connections: usize,
    ) -> thread::JoinHandle<rootcause::Result<()>> {
        spawn_test_server_with_shell(
            session,
            paths,
            Some(max_accepted_connections),
            crate::server::tests::shell_cmd_with_args("/bin/sh", &["-c", "sleep 30"]),
        )
    }

    fn spawn_test_server_with_shell(
        session: &SessionName,
        paths: &SessionPaths,
        max_accepted_connections: Option<usize>,
        shell_cmd: ShellCmd,
    ) -> thread::JoinHandle<rootcause::Result<()>> {
        spawn_test_server_with_user_config(
            session,
            paths,
            max_accepted_connections,
            shell_cmd,
            MuxrConfig::new().unwrap(),
        )
    }

    fn spawn_test_server_with_user_config(
        session: &SessionName,
        paths: &SessionPaths,
        max_accepted_connections: Option<usize>,
        shell_cmd: ShellCmd,
        user_config: MuxrConfig,
    ) -> thread::JoinHandle<rootcause::Result<()>> {
        thread::spawn({
            let session = session.clone();
            let paths = paths.clone();

            move || {
                let config = ServerConfig {
                    client_heartbeat_interval: TEST_CLIENT_HEARTBEAT_INTERVAL,
                    client_heartbeat_timeout: TEST_CLIENT_HEARTBEAT_TIMEOUT,
                    client_write_timeout: TEST_CLIENT_WRITE_TIMEOUT,
                    external_layout: None,
                    user_config: Arc::new(user_config),
                    session,
                    paths,
                    max_accepted_connections,
                    shell_cmd,
                };

                tokio::runtime::Runtime::new()
                    .context("failed to build muxr tokio runtime")?
                    .block_on(async {
                        prepare_session_dirs(&config.paths)?;

                        crate::server::tests::serve_prepared_async(&config).await
                    })
            }
        })
    }

    async fn attach_and_detach(session: &SessionName, paths: &SessionPaths) -> rootcause::Result<()> {
        let client = open_attached_client(session, paths).await?;

        detach_client(client).await?;

        Ok(())
    }

    async fn open_attached_client(
        session: &SessionName,
        paths: &SessionPaths,
    ) -> rootcause::Result<AttachedTestClient> {
        let mut connection = connect_client(paths).await?;

        connection.send_request(&attach_request(session)?).await?;
        let event = connection.recv_event().await?;

        let Some(ServerEvent::Attached(attached)) = event else {
            return Err(report!("Expected server attached response").attach(format!("{event:?}")));
        };

        let layout = attached.layout;
        let pane_regions = attached.pane_regions;
        let (reader, writer) = connection.split();

        Ok(AttachedTestClient {
            layout,
            pane_regions,
            reader,
            writer,
        })
    }

    async fn connect_client(paths: &SessionPaths) -> rootcause::Result<ClientConnection> {
        let started_at = Instant::now();

        loop {
            match ClientConnection::connect(&paths.socket).await {
                Ok(connection) => return Ok(connection),
                Err(error) => {
                    if started_at.elapsed() > SERVER_READY_TIMEOUT {
                        return Err(error);
                    }
                }
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn detach_client(mut client: AttachedTestClient) -> rootcause::Result<()> {
        client.writer.send_request(&ClientRequest::Detach).await?;

        read_client_until_detached(&mut client).await
    }

    async fn read_client_until_detached(client: &mut AttachedTestClient) -> rootcause::Result<()> {
        loop {
            match client.reader.recv_event().await? {
                Some(ServerEvent::Detached) => break,
                Some(ServerEvent::Ping) => client.writer.send_request(&ClientRequest::Pong).await?,
                Some(
                    ServerEvent::Attached(_)
                    | ServerEvent::Pong
                    | ServerEvent::Layout(_)
                    | ServerEvent::SidebarLayout(_)
                    | ServerEvent::PaneRegions(_)
                    | ServerEvent::Render(_),
                ) => {}
                Some(event) => return Err(report!("Expected detached event").attach(format!("{event:?}"))),
                None => return Err(report!("Expected detached event")),
            }
        }

        Ok(())
    }

    fn join_server_with_timeout(handle: thread::JoinHandle<rootcause::Result<()>>) -> rootcause::Result<()> {
        let started_at = Instant::now();

        while !handle.is_finished() {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr test server exit"));
            }

            thread::sleep(Duration::from_millis(10));
        }

        join_server(handle)
    }

    fn join_server(handle: thread::JoinHandle<rootcause::Result<()>>) -> rootcause::Result<()> {
        handle
            .join()
            .unwrap_or_else(|_| Err(report!("Test muxr server thread panicked")))
    }

    fn metadata(cmd_label: &str, started_at: u64) -> SessionMetadata {
        SessionMetadata {
            cmd_label: cmd_label.to_owned(),
            cwd: "/tmp".to_owned(),
            started_at,
        }
    }

    fn layout_active_tab_pane_regions(
        layout: &SessionLayout,
        size: &TerminalSize,
    ) -> rootcause::Result<Vec<PaneRegionTuple>> {
        Ok(layout
            .pane_regions(size)?
            .iter()
            .map(|region| {
                (
                    region.id.to_string(),
                    region.area.origin.col,
                    region.area.origin.row,
                    region.area.size.cols,
                    region.area.size.rows,
                )
            })
            .collect())
    }

    fn make_public_session_dirs(paths: &SessionPaths) -> rootcause::Result<()> {
        let state_root = state_root(paths)?;
        fs::create_dir_all(state_root).context("failed to create public muxr test dir")?;

        fs::set_permissions(state_root, fs::Permissions::from_mode(0o755))
            .context("failed to set public muxr test dir permissions")?;

        Ok(())
    }

    fn assert_session_state_is_private(paths: &SessionPaths) -> rootcause::Result<()> {
        assert_mode(state_root(paths)?, crate::session::files::PRIVATE_DIR_MODE)?;
        assert_mode(&paths.socket, PRIVATE_SOCKET_MODE)?;

        Ok(())
    }

    fn state_root(paths: &SessionPaths) -> rootcause::Result<&Path> {
        let socket_root = parent_path(&paths.socket, "socket root")?;

        parent_path(socket_root, "state root")
    }

    fn parent_path<'a>(path: &'a Path, label: &str) -> rootcause::Result<&'a Path> {
        path.parent()
            .ok_or_else(|| report!("Test path has no parent").attach(format!("label={label}")))
    }

    fn assert_mode(path: &Path, expected_mode: u32) -> rootcause::Result<()> {
        let mode = fs::metadata(path)
            .context("failed to inspect muxr test path mode")?
            .permissions()
            .mode()
            & 0o777;

        assert_that!(mode, eq(expected_mode));

        Ok(())
    }

    async fn read_test_layout_during_reap(
        paths: &SessionPaths,
        started_at: Instant,
    ) -> rootcause::Result<serde_json::Value> {
        loop {
            let bytes = fs::read(&paths.layout).context("failed to read muxr test layout")?;

            match serde_json::from_slice(&bytes) {
                // The server truncates the file before writing the new layout.
                Err(error) if error.is_eof() && started_at.elapsed() < SERVER_READY_TIMEOUT => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                result => return result.context("failed to parse muxr test layout").map_err(Into::into),
            }
        }
    }

    fn wait_for_path(path: &Path) -> rootcause::Result<()> {
        let started_at = Instant::now();

        loop {
            if path.exists() {
                return Ok(());
            }

            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr test path").attach(path.display().to_string()));
            }

            thread::sleep(Duration::from_millis(10));
        }
    }

    fn attach_request(session: &SessionName) -> rootcause::Result<ClientRequest> {
        Ok(ClientRequest::Attach(AttachRequest {
            session: session.clone(),
            terminal_size: terminal_size()?,
        }))
    }

    fn terminal_size() -> rootcause::Result<TerminalSize> {
        TerminalSize::new(80, 24)
    }

    async fn read_until_layout(client: &mut AttachedTestClient) -> rootcause::Result<LayoutSnapshot> {
        let started_at = Instant::now();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr layout update"));
            }

            let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                Ok(Ok(Some(event))) => event,
                Ok(Err(error)) => return Err(error),
                Ok(Ok(None)) | Err(_) => continue,
            };

            match event {
                ServerEvent::Layout(layout) => {
                    client.layout = layout.clone();

                    return Ok(layout);
                }
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::PaneRegions(regions) => client.pane_regions = regions,
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Pong
                | ServerEvent::SidebarLayout(_)
                | ServerEvent::Render(_)
                | ServerEvent::ScrollPaneLineResult { .. }
                | ServerEvent::Detached => {}
            }
        }
    }

    async fn read_until_pane_regions_matching(
        client: &mut AttachedTestClient,
        description: &str,
        condition: impl Fn(&PaneRegionsSnapshot) -> rootcause::Result<PaneRegionsMatch>,
    ) -> rootcause::Result<PaneRegionsSnapshot> {
        if condition(&client.pane_regions)? == PaneRegionsMatch::Matched {
            return Ok(client.pane_regions.clone());
        }

        read_next_pane_regions_matching(client, description, condition).await
    }

    async fn read_next_pane_regions_matching(
        client: &mut AttachedTestClient,
        description: &str,
        condition: impl Fn(&PaneRegionsSnapshot) -> rootcause::Result<PaneRegionsMatch>,
    ) -> rootcause::Result<PaneRegionsSnapshot> {
        let started_at = Instant::now();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                let latest = client
                    .pane_regions
                    .regions()
                    .iter()
                    .map(|region| format!("{}={}", region.id(), region.visible_top_row()))
                    .collect::<Vec<_>>()
                    .join(", ");

                return Err(report!("Timed out waiting for muxr pane regions update")
                    .attach(description.to_owned())
                    .attach(format!("latest={latest}")));
            }

            let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                Ok(Ok(Some(event))) => event,
                Ok(Err(error)) => return Err(error),
                Ok(Ok(None)) | Err(_) => continue,
            };

            match event {
                ServerEvent::PaneRegions(regions) => {
                    client.pane_regions = regions.clone();

                    if condition(&regions)? == PaneRegionsMatch::Matched {
                        return Ok(regions);
                    }
                }
                ServerEvent::Layout(layout) => client.layout = layout,
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Pong
                | ServerEvent::SidebarLayout(_)
                | ServerEvent::Render(_)
                | ServerEvent::ScrollPaneLineResult { .. }
                | ServerEvent::Detached => {}
            }
        }
    }

    async fn scroll_pane_line_until_noop(
        client: &mut AttachedTestClient,
        position: ClientMousePosition,
        direction: PaneScrollDirection,
        description: &str,
    ) -> rootcause::Result<()> {
        let started_at = Instant::now();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out preparing muxr scroll state").attach(description.to_owned()));
            }

            let scrolled = scroll_pane_line(client, position, direction).await?;

            if scrolled == PaneScrollLineStep::Noop {
                return Ok(());
            }
        }
    }

    async fn scroll_pane_line(
        client: &mut AttachedTestClient,
        position: ClientMousePosition,
        direction: PaneScrollDirection,
    ) -> rootcause::Result<PaneScrollLineStep> {
        client
            .writer
            .send_request(&ClientRequest::ScrollPaneLineAt { position, direction })
            .await?;

        let (actual_position, actual_direction, movement) = read_until_scroll_pane_line_result(client).await?;

        assert_that!((actual_position, actual_direction), eq((position, direction)));

        if matches!(movement, muxr_core::PaneScrollLineMove::Moved) {
            Ok(PaneScrollLineStep::Moved)
        } else {
            Ok(PaneScrollLineStep::Noop)
        }
    }

    async fn read_until_scroll_pane_line_result(
        client: &mut AttachedTestClient,
    ) -> rootcause::Result<(ClientMousePosition, PaneScrollDirection, muxr_core::PaneScrollLineMove)> {
        let started_at = Instant::now();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr scroll line result"));
            }

            let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                Ok(Ok(Some(event))) => event,
                Ok(Err(error)) => return Err(error),
                Ok(Ok(None)) | Err(_) => continue,
            };

            match event {
                ServerEvent::ScrollPaneLineResult {
                    position,
                    direction,
                    movement,
                } => return Ok((position, direction, movement)),
                ServerEvent::Layout(layout) => client.layout = layout,
                ServerEvent::PaneRegions(regions) => client.pane_regions = regions,
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Pong
                | ServerEvent::SidebarLayout(_)
                | ServerEvent::Render(_)
                | ServerEvent::Detached => {}
            }
        }
    }

    fn both_panes_have_scrollback(regions: &PaneRegionsSnapshot) -> rootcause::Result<PaneRegionsMatch> {
        Ok(
            if pane_region(regions, "pane-1")?.visible_top_row() > 0
                && pane_region(regions, "pane-2")?.visible_top_row() > 0
            {
                PaneRegionsMatch::Matched
            } else {
                PaneRegionsMatch::Waiting
            },
        )
    }

    fn pointed_pane_wheel_moved_only(
        regions: &PaneRegionsSnapshot,
        pane_1_before_wheel: u64,
        pane_2_before_wheel: u64,
    ) -> rootcause::Result<PaneRegionsMatch> {
        Ok(
            if pane_region(regions, "pane-1")?.visible_top_row() < pane_1_before_wheel
                && pane_region(regions, "pane-2")?.visible_top_row() == pane_2_before_wheel
            {
                PaneRegionsMatch::Matched
            } else {
                PaneRegionsMatch::Waiting
            },
        )
    }

    async fn read_until_sidebar_layout(client: &mut AttachedTestClient) -> rootcause::Result<LayoutSnapshot> {
        let started_at = Instant::now();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr sidebar layout update"));
            }

            let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                Ok(Ok(Some(event))) => event,
                Ok(Err(error)) => return Err(error),
                Ok(Ok(None)) | Err(_) => continue,
            };

            match event {
                ServerEvent::SidebarLayout(layout) => {
                    client.layout = layout.clone();

                    return Ok(layout);
                }
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::Layout(layout) => client.layout = layout,
                ServerEvent::PaneRegions(regions) => client.pane_regions = regions,
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Pong
                | ServerEvent::Render(_)
                | ServerEvent::ScrollPaneLineResult { .. }
                | ServerEvent::Detached => {}
            }
        }
    }

    async fn read_until_render_contains(client: &mut AttachedTestClient, needle: &[u8]) -> rootcause::Result<()> {
        let started_at = Instant::now();
        let mut rendered = String::new();
        let needle = String::from_utf8_lossy(needle);

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr rendered pty output").attach(rendered));
            }

            let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                Ok(Ok(Some(event))) => event,
                Ok(Err(error)) => return Err(error),
                Ok(Ok(None)) | Err(_) => continue,
            };

            match event {
                ServerEvent::Layout(layout) => client.layout = layout,
                ServerEvent::PaneRegions(regions) => client.pane_regions = regions,
                ServerEvent::Render(update) => {
                    rendered.push_str(&render_update_text(&update));

                    if rendered.contains(needle.as_ref()) {
                        return Ok(());
                    }
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Pong
                | ServerEvent::SidebarLayout(_)
                | ServerEvent::ScrollPaneLineResult { .. }
                | ServerEvent::Detached => {}
            }
        }
    }

    async fn read_until_render_contains_hex_bytes(
        client: &mut AttachedTestClient,
        expected: &[&str],
    ) -> rootcause::Result<()> {
        let started_at = Instant::now();
        let mut rendered = String::new();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr rendered hex bytes").attach(rendered));
            }

            let event = match tokio::time::timeout(Duration::from_millis(50), client.reader.recv_event()).await {
                Ok(Ok(Some(event))) => event,
                Ok(Err(error)) => return Err(error),
                Ok(Ok(None)) | Err(_) => continue,
            };

            match event {
                ServerEvent::Layout(layout) => client.layout = layout,
                ServerEvent::PaneRegions(regions) => client.pane_regions = regions,
                ServerEvent::Render(update) => {
                    rendered.push_str(&render_update_text(&update));
                    let tokens = rendered.split_whitespace().collect::<Vec<_>>();

                    if tokens.windows(expected.len()).any(|window| window == expected) {
                        return Ok(());
                    }
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Pong
                | ServerEvent::SidebarLayout(_)
                | ServerEvent::ScrollPaneLineResult { .. }
                | ServerEvent::Detached => {}
            }
        }
    }

    async fn flood_input_until_ready(client: &mut AttachedTestClient) -> rootcause::Result<()> {
        let mut rendered = String::new();
        let mut shell_released = false;

        // Keep two batches in flight. Each Pong confirms the server consumed one batch,
        // so the client can sustain the flood without burying heartbeat replies behind queued input.
        send_input_batch(&mut client.writer).await?;
        send_input_batch(&mut client.writer).await?;

        while let Some(event) = client.reader.recv_event().await? {
            match event {
                ServerEvent::Render(update) => {
                    rendered.push_str(&render_update_text(&update));

                    if rendered.contains("ready") {
                        return Ok(());
                    }
                }
                ServerEvent::Ping => client.writer.send_request(&ClientRequest::Pong).await?,
                ServerEvent::Pong => {
                    send_input_batch(&mut client.writer).await?;

                    if !shell_released {
                        client
                            .writer
                            .send_request(&ClientRequest::Input(b"\n".to_vec()))
                            .await?;

                        shell_released = true;
                    }
                }
                ServerEvent::Error(error) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                ServerEvent::Attached(_)
                | ServerEvent::Deleted
                | ServerEvent::Layout(_)
                | ServerEvent::SidebarLayout(_)
                | ServerEvent::PaneRegions(_)
                | ServerEvent::ScrollPaneLineResult { .. }
                | ServerEvent::Detached => {}
            }
        }

        Err(report!("Server closed during input flood").attach(rendered))
    }

    async fn send_input_batch(writer: &mut ClientRequestWriter) -> rootcause::Result<()> {
        for _ in 0..128 {
            writer.send_request(&ClientRequest::Input(Vec::new())).await?;
        }

        writer.send_request(&ClientRequest::Ping).await
    }

    async fn read_connection_until_render_contains(
        connection: &mut ClientConnection,
        needle: &[u8],
    ) -> rootcause::Result<()> {
        let started_at = Instant::now();
        let mut rendered = String::new();
        let needle = String::from_utf8_lossy(needle);

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr rendered pty output").attach(rendered));
            }

            match tokio::time::timeout(Duration::from_millis(50), connection.recv_event()).await {
                Ok(Ok(Some(ServerEvent::Render(update)))) => {
                    rendered.push_str(&render_update_text(&update));

                    if rendered.contains(needle.as_ref()) {
                        return Ok(());
                    }
                }
                Ok(Ok(Some(ServerEvent::Ping))) => connection.send_request(&ClientRequest::Pong).await?,
                Ok(Ok(Some(ServerEvent::Error(error)))) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                Ok(Ok(
                    Some(
                        ServerEvent::Attached(_)
                        | ServerEvent::Deleted
                        | ServerEvent::Pong
                        | ServerEvent::Layout(_)
                        | ServerEvent::SidebarLayout(_)
                        | ServerEvent::PaneRegions(_)
                        | ServerEvent::ScrollPaneLineResult { .. }
                        | ServerEvent::Detached,
                    )
                    | None,
                ))
                | Err(_) => {}
                Ok(Err(error)) => return Err(error),
            }
        }
    }

    async fn read_connection_until_detached(connection: &mut ClientConnection) -> rootcause::Result<()> {
        let started_at = Instant::now();

        loop {
            if started_at.elapsed() > SERVER_READY_TIMEOUT {
                return Err(report!("Timed out waiting for muxr detach ack"));
            }

            match tokio::time::timeout(Duration::from_millis(50), connection.recv_event()).await {
                Ok(Ok(Some(ServerEvent::Detached))) => return Ok(()),
                Ok(Ok(Some(ServerEvent::Ping))) => connection.send_request(&ClientRequest::Pong).await?,
                Ok(Ok(Some(ServerEvent::Error(error)))) => {
                    return Err(report!("Test server returned error").attach(format!("{error:?}")));
                }
                Ok(Ok(
                    Some(
                        ServerEvent::Attached(_)
                        | ServerEvent::Deleted
                        | ServerEvent::Pong
                        | ServerEvent::Layout(_)
                        | ServerEvent::SidebarLayout(_)
                        | ServerEvent::PaneRegions(_)
                        | ServerEvent::Render(_)
                        | ServerEvent::ScrollPaneLineResult { .. },
                    )
                    | None,
                ))
                | Err(_) => {}
                Ok(Err(error)) => return Err(error),
            }
        }
    }

    fn render_update_text(update: &RenderUpdate) -> String {
        match update {
            RenderUpdate::Baseline(baseline) => render_rows_text(baseline.rows()),
            RenderUpdate::Diff(diff) => render_rows_text(diff.rows()),
        }
    }

    fn render_rows_text(rows: &[RenderRowSpan]) -> String {
        rows.iter()
            .map(|row| row.cells().iter().map(RenderCell::text).collect::<String>())
            .collect()
    }

    fn pane_region<'a>(regions: &'a PaneRegionsSnapshot, pane_id: &str) -> rootcause::Result<&'a PaneRegionSnapshot> {
        regions
            .regions()
            .iter()
            .find(|region| region.id().to_string() == pane_id)
            .ok_or_else(|| report!("Expected muxr test pane region").attach(format!("pane_id={pane_id}")))
    }

    fn pane_position(regions: &PaneRegionsSnapshot, pane_id: &str) -> rootcause::Result<ClientMousePosition> {
        let region = pane_region(regions, pane_id)?;

        Ok(ClientMousePosition {
            row: region.row(),
            col: region.col(),
        })
    }

    fn assert_final_layout_metadata(
        paths: &SessionPaths,
        expected_code: u64,
        expected_result: &str,
    ) -> rootcause::Result<()> {
        let layout: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.layout).context("failed to read muxr test layout metadata")?)
                .context("failed to parse muxr test layout metadata")?;

        let pane = &layout["tabs"][0]["pane_tree"];

        assert_that!(layout["version"].as_u64(), eq(Some(u64::from(crate::state::VERSION))));
        assert_that!(layout["session"].as_str(), eq(Some("work")));
        assert_that!(layout["active_tab"].as_u64(), eq(Some(1)));
        assert_that!(layout["tabs"][0]["active_pane"].as_u64(), eq(Some(1)));
        assert_that!(pane["id"].as_u64(), eq(Some(1)));
        assert_that!(pane["cmd_label"].as_str(), eq(Some("sh")));
        assert_that!(pane["started_at"].as_u64(), some(anything()));
        assert_that!(pane["state"]["kind"].as_str(), eq(Some("process_exited")));
        assert_that!(pane["state"]["at"].as_u64(), some(anything()));
        assert_that!(pane["state"]["status"]["code"].as_u64(), eq(Some(expected_code)));
        assert_that!(pane["state"]["status"]["result"].as_str(), eq(Some(expected_result)));

        Ok(())
    }

    fn assert_layout_metadata_tabs(
        paths: &SessionPaths,
        expected_tabs: &[u64],
        expected_active: u64,
    ) -> rootcause::Result<()> {
        let layout: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.layout).context("failed to read muxr test layout metadata")?)
                .context("failed to parse muxr test layout metadata")?;

        let Some(tabs) = layout["tabs"].as_array() else {
            return Err(report!("Test layout metadata tabs are missing"));
        };

        let actual_tabs = tabs
            .iter()
            .map(|tab| {
                tab["id"]
                    .as_u64()
                    .ok_or_else(|| report!("Test layout metadata tab id is missing"))
            })
            .collect::<rootcause::Result<Vec<_>>>()?;

        assert_that!(layout["active_tab"].as_u64(), eq(Some(expected_active)));
        assert_that!(actual_tabs, eq(expected_tabs.to_vec()));

        Ok(())
    }

    fn assert_layout_metadata_panes(
        paths: &SessionPaths,
        expected_panes: &[u64],
        expected_active: u64,
    ) -> rootcause::Result<()> {
        let layout: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.layout).context("failed to read muxr test layout metadata")?)
                .context("failed to parse muxr test layout metadata")?;

        let actual_panes = json_pane_tree_pane_ids(&layout["tabs"][0]["pane_tree"])?;

        assert_that!(layout["tabs"][0]["active_pane"].as_u64(), eq(Some(expected_active)));
        assert_that!(actual_panes, eq(expected_panes.to_vec()));

        Ok(())
    }

    fn assert_final_closed_layout_metadata(paths: &SessionPaths) -> rootcause::Result<()> {
        let layout: serde_json::Value =
            serde_json::from_slice(&fs::read(&paths.layout).context("failed to read muxr test layout metadata")?)
                .context("failed to parse muxr test layout metadata")?;

        let pane = &layout["tabs"][0]["pane_tree"];

        assert_that!(layout["active_tab"].as_u64(), eq(Some(1)));
        assert_that!(layout["tabs"][0]["active_pane"].as_u64(), eq(Some(1)));
        assert_that!(pane["id"].as_u64(), eq(Some(1)));
        assert_that!(pane["state"]["kind"].as_str(), eq(Some("closed")));
        assert_that!(pane["state"]["at"].as_u64(), some(anything()));
        assert_that!(pane["state"].get("status"), none());

        Ok(())
    }

    fn json_pane_tree_pane_ids(node: &serde_json::Value) -> rootcause::Result<Vec<u64>> {
        let mut ids = Vec::new();
        collect_json_pane_tree_pane_ids(node, &mut ids)?;

        Ok(ids)
    }

    fn collect_json_pane_tree_pane_ids(node: &serde_json::Value, ids: &mut Vec<u64>) -> rootcause::Result<()> {
        match node["kind"].as_str() {
            Some("pane") => {
                let Some(id) = node["id"].as_u64() else {
                    return Err(report!("Test layout metadata pane id is missing"));
                };

                ids.push(id);

                Ok(())
            }
            Some("split") => {
                collect_json_pane_tree_pane_ids(&node["first"], ids)?;

                collect_json_pane_tree_pane_ids(&node["second"], ids)
            }
            Some(kind) => Err(report!("Test layout metadata pane tree kind is invalid").attach(format!("kind={kind}"))),
            None => Err(report!("Test layout metadata pane tree kind is missing")),
        }
    }

    fn runtime() -> rootcause::Result<tokio::runtime::Runtime> {
        Ok(tokio::runtime::Runtime::new().context("failed to build muxr server test runtime")?)
    }
}

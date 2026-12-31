use std::time::Duration;

use muxr_core::AttachRequest;
use muxr_core::ServerEvent;
use muxr_transport::ServerConnection;
use rootcause::report;
use tokio::sync::mpsc::Sender;
use tokio::task::JoinError;
use tokio::task::JoinSet;
use tokio::time;

use crate::server::ServerConfig;
use crate::session::runtime::ClientSessionTaskRuntime;
use crate::session::runtime::SessionClientHandshake;
use crate::session::runtime::SessionHandshakeMessage;

const CLIENT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

pub fn spawn_client_handshake_task(
    connection: ServerConnection,
    handshake_sender: &Sender<SessionClientHandshake>,
    client_tasks: &mut JoinSet<rootcause::Result<()>>,
) {
    let handshake_sender = handshake_sender.clone();

    client_tasks.spawn(async move {
        let mut connection = connection;
        let message = read_client_handshake(&mut connection).await?;

        if handshake_sender
            .send(SessionClientHandshake { connection, message })
            .await
            .is_err()
        {
            return Ok(());
        }

        Ok(())
    });
}

pub fn spawn_client_session_task(
    config: &ServerConfig,
    runtime: ClientSessionTaskRuntime,
    connection: ServerConnection,
    attach_request: AttachRequest,
    client_tasks: &mut JoinSet<rootcause::Result<()>>,
) {
    let config = config.clone();

    client_tasks.spawn(async move { runtime.run_client_session(&config, connection, attach_request).await });
}

pub async fn join_client_tasks(mut client_tasks: JoinSet<rootcause::Result<()>>) -> rootcause::Result<()> {
    let mut first_error = None;

    while let Some(result) = client_tasks.join_next().await {
        if let Err(error) = client_task_result(result)
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }

    first_error.map_or(Ok(()), Err)
}

pub fn client_task_result(result: Result<rootcause::Result<()>, JoinError>) -> rootcause::Result<()> {
    result.unwrap_or_else(|error| Err(report!("Server client task panicked").attach(format!("{error}"))))
}

/// Send one event on a pre-attach connection with the server's bounded write timeout.
///
/// # Errors
/// This function reports send failures and timeouts as an outcome instead of an error.
pub async fn send_connection_event_with_timeout(
    connection: &mut ServerConnection,
    event: &ServerEvent,
    client_write_timeout: Duration,
) -> rootcause::Result<ConnectionEventSend> {
    match time::timeout(client_write_timeout, connection.send_event(event)).await {
        Ok(Ok(())) => Ok(ConnectionEventSend::Sent),
        Ok(Err(_)) | Err(_) => Ok(ConnectionEventSend::Failed),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionEventSend {
    Failed,
    Sent,
}

async fn read_client_handshake(connection: &mut ServerConnection) -> rootcause::Result<SessionHandshakeMessage> {
    match time::timeout(CLIENT_HANDSHAKE_TIMEOUT, connection.recv_request()).await {
        Ok(Ok(request)) => Ok(SessionHandshakeMessage::from_first_request(request)),
        Ok(Err(error)) => Err(error),
        Err(_elapsed) => Ok(SessionHandshakeMessage::ClientDisconnected),
    }
}

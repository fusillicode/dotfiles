fn run() {
    info!("starting"; "id" => id);
    tracing::warn!(user_id = %id, "payment failed");
    tracing::error!(kind = "server_error", summary = "unchanged", "server stopped");
    debug!(target: "worker", "loading {}", "config");
    trace!(?id, r#"reading {path}"#);
    log::info!(format!("received {count}"));
    warn!("{} failed", "unchanged");
    debug!("Ready");
    error!(kind = "no message");
    warn!(message);
    warn!(concat!("bad ", "{}"), "argument");
    info!(key = "value"; "log message");
    info!(target: "worker", ?id);
    unrelated!("unchanged");
    report!("unrelated error");
}

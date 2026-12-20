//! The signals that ask a worker to stop.

/// Completes when the process is asked to stop: SIGTERM, sent by systemd, Docker and Kubernetes,
/// or Ctrl+C (SIGINT). For [`Consumer::run_until`](crate::Consumer::run_until).
///
/// The signals are caught from the moment it is first polled, and no longer end the process by
/// themselves afterwards.
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                let name = tokio::select! {
                    _ = terminate.recv() => "SIGTERM",
                    () = ctrl_c() => "SIGINT",
                };
                tracing::info!("{name} received: no new message will be taken");
                return;
            }
            Err(error) => tracing::error!("cannot listen for SIGTERM, only Ctrl+C stops cleanly: {error}"),
        }
    }

    ctrl_c().await;
    tracing::info!("Ctrl+C received: no new message will be taken");
}

async fn ctrl_c() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!("cannot listen for Ctrl+C: {error}");
        std::future::pending::<()>().await;
    }
}

//! One message's life around its handler: time limits, interruption, lost connections.

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use super::BoxFuture;
use crate::{Error, HandlerError, HandlerResult, Result};

/// A handler that was told to stop, or a broker call made while stopping, gets this long.
pub(super) const LAST_MOMENTS: Duration = Duration::from_secs(5);

/// A `receive` that lasted longer than this was connected: no connection attempt takes that long.
pub(super) const CONNECTED_AFTER: Duration = Duration::from_secs(35);

/// How a handler ended.
pub(super) enum Ran {
    Finished(HandlerResult),
    /// It was stopped after this long.
    TooLong(Duration),
    /// It was stopped because the worker had to.
    Interrupted,
}

/// Tells the tasks that the time to stop cleanly is over.
#[derive(Clone)]
pub(super) struct Stop(pub(super) watch::Receiver<bool>);

impl Stop {
    async fn wait(&mut self) {
        if self.0.wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// Runs a handler in its own task, so that a panic is caught, and stops it after `limit` or when
/// the worker must stop.
pub(super) async fn run_handler(handler: BoxFuture, limit: Option<Duration>, stop: &mut Stop) -> Ran {
    let finished = |joined: Result<HandlerResult, tokio::task::JoinError>| {
        Ran::Finished(joined.unwrap_or_else(|error| {
            Err(HandlerError::retry(format!(
                "the handler panicked: {}",
                panic_message(error)
            )))
        }))
    };
    let mut task = tokio::spawn(handler);
    let cut = tokio::select! {
        biased;
        joined = &mut task => return finished(joined),
        () = stop.wait() => Ran::Interrupted,
        limit = async {
            match limit {
                Some(limit) => {
                    tokio::time::sleep(limit).await;
                    limit
                }
                None => std::future::pending().await,
            }
        } => Ran::TooLong(limit),
    };

    task.abort();
    match tokio::time::timeout(LAST_MOMENTS, &mut task).await {
        Ok(Err(error)) if error.is_cancelled() => cut,
        // It finished just before it was stopped: its result counts.
        Ok(joined) => finished(joined),
        Err(_elapsed) => {
            tracing::error!(
                "a handler could not be stopped, it is still running: it blocks without `.await` \
                 (use tokio::task::spawn_blocking for such work)"
            );
            cut
        }
    }
}

/// A lost connection, and the attempts made since.
pub(super) struct Outage {
    pub(super) since: Instant,
    attempts: u32,
}

impl Outage {
    pub(super) fn start() -> Self {
        Self {
            since: Instant::now(),
            attempts: 0,
        }
    }

    /// How long to wait before trying again, or `None` when it is pointless or has lasted too long.
    pub(super) fn next_wait(&mut self, error: &Error, reconnect_for: Duration) -> Option<Duration> {
        if !error.is_connection_lost() || self.since.elapsed() >= reconnect_for {
            return None;
        }
        // 0.5 s, 1 s, 2 s, 4 s, then every 5 s.
        let wait = Duration::from_millis(500 * 2_u64.pow(self.attempts.min(4)));
        self.attempts += 1;
        Some(wait.min(Duration::from_secs(5)))
    }
}

/// Tells the transport what became of a message, again if the connection is lost meanwhile: a
/// message already handled would otherwise be handled twice.
pub(super) async fn settle<F: Future<Output = Result<()>>>(
    message_type: &str,
    action: &str,
    reconnect_for: Duration,
    stop: &mut Stop,
    operation: impl Fn() -> F,
) {
    let mut outage = Outage::start();
    let error = loop {
        let error = tokio::select! {
            biased;
            settled = operation() => match settled {
                Ok(()) => return,
                Err(error) => error,
            },
            () = async { stop.wait().await; tokio::time::sleep(LAST_MOMENTS).await } => {
                tracing::warn!(
                    message_type,
                    "{message_type}: the worker had to stop before it could {action}; the transport will \
                     deliver it again"
                );
                return;
            }
        };
        // The receipt died with its connection: the broker delivers the message again.
        if matches!(error, Error::ConnectionClosed(_)) {
            break error;
        }
        let Some(wait) = outage.next_wait(&error, reconnect_for) else {
            break error;
        };
        tokio::select! {
            biased;
            () = stop.wait() => break error,
            () = tokio::time::sleep(wait) => {}
        }
    };
    tracing::error!(
        message_type,
        code = error.code(),
        "{message_type}: could not {action}; the transport will deliver it again: {error}"
    );
}

pub(super) fn panic_message(error: tokio::task::JoinError) -> String {
    if !error.is_panic() {
        return error.to_string();
    }
    let payload = error.into_panic();
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into())
}

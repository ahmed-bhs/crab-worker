use crab_worker::{HandlerError, HandlerResult};

use crate::messages::{Sum, SumComputed};
use crate::services::Services;

/// Like a PHP `#[AsMessageHandler]` class's `__invoke(Sum $message)`.
///
/// Computes in Rust, then sends the result back to PHP, where a handler persists it with
/// Doctrine or Eloquent, listeners and validation included.
///
/// - `Ok(())`: done, the message is removed.
/// - `Err(HandlerError::reject(..))`: will never succeed, like `UnrecoverableMessageHandlingException`.
/// - any other error (with `?`): retried later, like any other exception.
pub async fn sum(services: Services, message: Sum) -> HandlerResult {
    let total = message
        .a
        .checked_add(message.b)
        .ok_or_else(|| HandlerError::reject(format!("{} + {} overflows a 64-bit integer", message.a, message.b)))?;

    services.php.send(&SumComputed { total }).await?;
    tracing::info!(a = message.a, b = message.b, total, "sum computed and sent to PHP");

    Ok(())
}

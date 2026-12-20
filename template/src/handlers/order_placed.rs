use crab_worker::sqlx;
use crab_worker::{HandlerError, HandlerResult};

use crate::messages::OrderPlaced;
use crate::services::Services;

/// Writes to Symfony's database, in the table Doctrine maps the `Order` entity to.
///
/// A database error (`?`) is retried; an order that does not exist never will be.
pub async fn order_placed(services: Services, message: OrderPlaced) -> HandlerResult {
    let updated = sqlx::query("UPDATE orders SET status = 'placed' WHERE id = $1")
        .bind(message.order_id)
        .execute(&services.db)
        .await?;

    if updated.rows_affected() == 0 {
        return Err(HandlerError::reject(format!("no order {}", message.order_id)));
    }

    tracing::info!(order_id = message.order_id, "order placed");

    Ok(())
}

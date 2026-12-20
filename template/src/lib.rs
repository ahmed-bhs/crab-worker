//! The worker: messages, handlers, and the routing between them.

pub mod handlers;
pub mod messages;
pub mod services;

use crab_worker::{Consumer, Transport};

use crate::services::Services;

/// Every handler of this worker. Add a line here for each new message class.
pub fn consumer<T: Transport>(transport: T, services: Services) -> Consumer<T> {
    Consumer::new(transport)
        // Computes, then sends the result back to Symfony, which persists it with Doctrine.
        .route_with(services.clone(), handlers::sum)
        // Writes to Symfony's database directly, in SQL.
        .route_with(services, handlers::order_placed)
}

//! Handler tests against the real database: `make test-db`.
//!
//! Each test works in a temporary `orders` table, visible to its own connection only:
//! the real table is never touched.

use crab_worker::HandlerError;
use crab_worker::sqlx::{self, PgPool};
use worker::handlers::order_placed;
use worker::messages::OrderPlaced;
use worker::services::Services;

async fn services() -> Services {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL, from Symfony's .env");
    // One connection, so that the temporary table is seen by every query.
    let db: PgPool = crab_worker::database::postgres_from_url(&url, 1).await.unwrap();

    sqlx::query("CREATE TEMPORARY TABLE orders (id BIGINT PRIMARY KEY, status TEXT NOT NULL)")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO orders VALUES (1, 'new')")
        .execute(&db)
        .await
        .unwrap();

    Services {
        db,
        ..Services::for_tests()
    }
}

#[tokio::test]
#[ignore = "needs the database: make test-db"]
async fn marks_the_order_as_placed() {
    let services = services().await;

    order_placed(services.clone(), OrderPlaced { order_id: 1 })
        .await
        .unwrap();

    let status: String = sqlx::query_scalar("SELECT status FROM orders WHERE id = 1")
        .fetch_one(&services.db)
        .await
        .unwrap();
    assert_eq!(status, "placed");
}

#[tokio::test]
#[ignore = "needs the database: make test-db"]
async fn rejects_an_unknown_order() {
    let result = order_placed(services().await, OrderPlaced { order_id: 404 }).await;

    assert!(matches!(result, Err(HandlerError::Reject(_))));
}

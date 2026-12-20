//! A worker for the `App\Message\Sum` messages Symfony sends to its `rust` transport.
//!
//! ```text
//! CRAB_WORKER_DSN='redis://localhost:6379/rust' cargo run --example worker
//! CRAB_WORKER_DSN='amqp://guest:guest@localhost:5672/%2f/rust' cargo run --example worker
//! DATABASE_URL='postgresql://app:pass@localhost/app' CRAB_WORKER_DSN='doctrine://default?queue_name=rust' cargo run --example worker
//! ```

use crab_worker::{Consumer, HandlerError, HandlerResult};
use serde::Deserialize;

/// `App\Message\Sum`, as Symfony's serializer writes it.
#[derive(Debug, Deserialize)]
struct Sum {
    a: i64,
    b: i64,
}

async fn sum(message: Sum) -> HandlerResult {
    let total = message
        .a
        .checked_add(message.b)
        .ok_or_else(|| HandlerError::reject("overflow"))?;
    tracing::info!("{} + {} = {total}", message.a, message.b);

    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_env_filter("info").init();

    let dsn = std::env::var("CRAB_WORKER_DSN").map_err(|_| "set CRAB_WORKER_DSN, as in Symfony's .env")?;
    let transport = crab_worker::connect(&dsn).await?;

    Consumer::new(transport)
        .handle(r"App\Message\Sum", sum)
        .concurrency(32)
        .run_until(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;

    Ok(())
}

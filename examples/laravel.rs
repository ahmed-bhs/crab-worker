//! A worker for the `App\Jobs\SendInvoice` jobs Laravel dispatches to its `rust` queue.
//!
//! It reads Laravel's own `.env` variables (`QUEUE_CONNECTION`, `REDIS_HOST`, `DB_HOST`...):
//!
//! ```text
//! set -a; . ../my-laravel-app/.env; set +a
//! CRAB_WORKER_DSN='laravel://?queue=rust' cargo run --example laravel
//! ```
//!
//! On the Laravel side: `SendInvoice::dispatch(...)->onQueue('rust');`. With `STOP_AFTER=3`,
//! it stops after three jobs (tests/interop/laravel.sh).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crab_worker::{Consumer, HandlerError, HandlerResult};
use serde::Deserialize;
use tokio::sync::Notify;

/// `App\Jobs\SendInvoice`: its properties, public, protected or private, by name.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendInvoice {
    order_id: i64,
    email: String,
    lines: Vec<Line>,
    total: f64,
    note: Option<String>,
    urgent: bool,
    /// A PHP enum gives its case name.
    priority: Priority,
    /// A date gives an ISO 8601 string.
    due_at: String,
    currency: String,
}

#[derive(Debug, Deserialize)]
struct Line {
    sku: String,
    qty: u32,
}

#[derive(Debug, Deserialize)]
enum Priority {
    Low,
    High,
}

fn send_invoice(job: &SendInvoice) -> HandlerResult {
    if 13 == job.order_id {
        // Failed for good: Laravel's failed_jobs, then `php artisan queue:retry` if needed.
        return Err(HandlerError::reject(format!("order {} does not exist", job.order_id)));
    }
    let skus: Vec<String> = job
        .lines
        .iter()
        .map(|line| format!("{}x{}", line.qty, line.sku))
        .collect();
    tracing::info!(
        "invoice for order {} to {}: {} = {:.2} {} ({:?}, due {}, urgent: {}, note: {:?})",
        job.order_id,
        job.email,
        skus.join(" "),
        job.total,
        job.currency,
        job.priority,
        job.due_at,
        job.urgent,
        job.note,
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_env_filter("info").init();

    let dsn = std::env::var("CRAB_WORKER_DSN").map_err(|_| "set CRAB_WORKER_DSN, for example laravel://?queue=rust")?;
    let stop_after: Option<usize> = std::env::var("STOP_AFTER").ok().and_then(|count| count.parse().ok());
    let transport = crab_worker::connect(&dsn).await?;

    let handled = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(Notify::new());
    let (counter, notify) = (handled.clone(), done.clone());

    Consumer::new(transport)
        .handle(r"App\Jobs\SendInvoice", move |job: SendInvoice| {
            let (counter, notify) = (counter.clone(), notify.clone());
            async move {
                let result = send_invoice(&job);
                if stop_after.is_some_and(|stop| counter.fetch_add(1, Ordering::SeqCst) + 1 >= stop) {
                    notify.notify_one();
                }
                result
            }
        })
        .run_until(async move {
            tokio::select! {
                () = crab_worker::shutdown_signal() => {}
                () = done.notified() => {}
            }
        })
        .await?;

    Ok(())
}

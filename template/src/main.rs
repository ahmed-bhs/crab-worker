use std::process::ExitCode;
use std::time::Duration;

use crab_worker::RetryPolicy;

fn main() -> ExitCode {
    // RUST_LOG=debug shows every message handled; info shows start, stop and failures.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // The code tells the supervisor what to do: 78 (configuration) will fail again,
            // 69 and 75 (broker unreachable or lost) are worth a restart.
            tracing::error!(
                code = error.code(),
                hint = error.hint(),
                "the worker cannot run: {error}"
            );
            ExitCode::from(error.exit_code())
        }
    }
}

fn start() -> crab_worker::Result<()> {
    // The PHP app's .env files, read as Symfony or Laravel read them, before any thread starts.
    // Variables set by systemd, Docker or Kubernetes win.
    let app_dir = std::env::var("CRAB_WORKER_APP_DIR").unwrap_or_else(|_| "..".into());
    crab_worker::env::load(app_dir)?;

    tokio::runtime::Runtime::new()
        .map_err(|error| crab_worker::Error::Config(format!("cannot start the runtime: {error}")))?
        .block_on(run())
}

async fn run() -> crab_worker::Result<()> {
    let dsn = std::env::var("CRAB_WORKER_DSN").map_err(|_| {
        crab_worker::Error::Config(
            "CRAB_WORKER_DSN is not set in the PHP app's .env (or CRAB_WORKER_APP_DIR is not that app)".into(),
        )
    })?;

    let transport = crab_worker::connect(&dsn).await?;
    let services = worker::services::Services::from_env().await?;

    worker::consumer(transport, services)
        // Symfony's retry_strategy, from the CRAB_WORKER_* variables messenger.yaml reads too.
        .retry_policy(RetryPolicy::from_env()?)
        .concurrency(32)
        // A stuck handler is stopped and its message retried. Keep it under the transport's
        // redeliver_timeout (Symfony, 1 h) or retry_after (Laravel, 90 s).
        .handler_timeout(Duration::from_secs(60))
        // When asked to stop, wait this long, then give back what is not finished. Keep it 10 s
        // under what systemd, Docker or Kubernetes allows: see docs/deployment.md.
        .shutdown_timeout(Duration::from_secs(20))
        .run_until(crab_worker::shutdown_signal())
        .await
}

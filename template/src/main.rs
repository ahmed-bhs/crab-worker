use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    // RUST_LOG=debug shows every message handled; info shows start, stop and failures.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    match run().await {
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

async fn run() -> crab_worker::Result<()> {
    let dsn = std::env::var("CRAB_WORKER_DSN").map_err(|_| {
        crab_worker::Error::Config(
            "CRAB_WORKER_DSN is not set: the queue's DSN, from Symfony's or Laravel's .env".into(),
        )
    })?;

    let transport = crab_worker::connect(&dsn).await?;
    let services = worker::services::Services::from_env().await?;

    worker::consumer(transport, services)
        .concurrency(32)
        .run_until(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await
}

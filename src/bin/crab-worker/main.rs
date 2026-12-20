//! Looks into a Symfony Messenger transport or a Laravel queue, and sends to it.
//!
//! ```text
//! crab-worker check              # what the worker needs: queue, serializer, database...
//! crab-worker stats              # ready, delayed and in-progress messages
//! crab-worker peek [N]           # the next N messages (10 by default)
//! crab-worker --dsn <DSN> stats  # another DSN than $CRAB_WORKER_DSN
//! ```

mod check;

use std::path::Path;
use std::process::ExitCode;

use crab_worker::{Inspect, Peeked, Stats};

const USAGE: &str = "\
Looks into a Symfony Messenger transport or a Laravel queue without consuming
anything, and sends messages to it.

Usage:
  crab-worker [--dsn <DSN>] check
  crab-worker [--dsn <DSN>] stats
  crab-worker [--dsn <DSN>] peek [N] [--save <DIR>]
  crab-worker [--dsn <DSN>] send <PHP class> <JSON body>

check tests everything the worker needs (.env, queue, message format, database)
and says how to fix what is wrong. It exits with 0 when the worker can start.

The DSN defaults to $CRAB_WORKER_DSN. The .env files of the PHP app in the current
folder (or $CRAB_WORKER_APP_DIR) are read first, as Symfony or Laravel read them. Symfony: doctrine://, amqp://, redis://
(doctrine:// also reads $DATABASE_URL). Laravel: laravel://redis, laravel://database
or laravel:// (QUEUE_CONNECTION), with Laravel's .env variables (REDIS_HOST, DB_HOST...).

Exit codes: 0 success, 64 wrong command line, 65 bad data, 69 broker unreachable,
75 temporary failure, 78 configuration error.";

/// Exit code of a wrong command line (`sysexits.h`); the others come from [`crab_worker::Error::exit_code`].
const EXIT_USAGE: u8 = 64;

enum Failure {
    /// `check` found a problem, and printed it.
    Check(u8),
    /// The command line is wrong.
    Usage(String),
    Crab(crab_worker::Error),
}

impl From<crab_worker::Error> for Failure {
    fn from(error: crab_worker::Error) -> Self {
        Self::Crab(error)
    }
}

fn usage(message: impl std::fmt::Display) -> Failure {
    Failure::Usage(format!("{message}\n\n{USAGE}"))
}

fn main() -> ExitCode {
    // Warnings (a misspelled DSN option…) on stderr; more with RUST_LOG=debug.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .without_time()
        .with_target(false)
        .init();

    // The PHP app's .env files, before any thread starts: run it from the app's folder, or
    // point CRAB_WORKER_APP_DIR at it. Variables already set win.
    let app_dir = std::env::var("CRAB_WORKER_APP_DIR").unwrap_or_else(|_| ".".into());
    let outcome = crab_worker::env::load(&app_dir)
        .map_err(Failure::Crab)
        .and_then(|loaded| {
            tracing::debug!(files = ?loaded.files, "environment loaded");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| Failure::Crab(crab_worker::Error::Config(format!("cannot start: {error}"))))?;
            runtime.block_on(run(std::env::args().skip(1).collect(), Path::new(&app_dir), &loaded))
        });

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Check(code)) => ExitCode::from(code),
        Err(Failure::Usage(message)) => {
            eprintln!("error[usage]: {message}");
            ExitCode::from(EXIT_USAGE)
        }
        Err(Failure::Crab(error)) => {
            eprintln!("error[{}]: {error}\n  hint: {}", error.code(), error.hint());
            ExitCode::from(error.exit_code())
        }
    }
}

async fn run(mut args: Vec<String>, app_dir: &Path, app: &crab_worker::env::Loaded) -> Result<(), Failure> {
    if args.is_empty() || args.iter().any(|arg| matches!(arg.as_str(), "-h" | "--help" | "help")) {
        println!("{USAGE}");
        return Ok(());
    }

    let dsn = match args.iter().position(|arg| "--dsn" == arg) {
        Some(index) if index + 1 < args.len() => {
            let dsn = args.remove(index + 1);
            args.remove(index);
            Some(dsn)
        }
        Some(_) => return Err(usage("--dsn needs a value: --dsn redis://localhost:6379/rust")),
        None => std::env::var("CRAB_WORKER_DSN").ok().filter(|dsn| !dsn.is_empty()),
    };
    if args.first().is_some_and(|command| "check" == command) {
        return match Box::pin(check::run(dsn, app_dir, app)).await {
            0 => Ok(()),
            code => Err(Failure::Check(code)),
        };
    }
    let dsn = dsn.ok_or_else(|| {
        crab_worker::Error::Config(
            "CRAB_WORKER_DSN is not set: run from the PHP app's folder, set CRAB_WORKER_APP_DIR, or pass --dsn <DSN>"
                .into(),
        )
    })?;

    let save = match args.iter().position(|arg| "--save" == arg) {
        Some(index) if index + 1 < args.len() => {
            let dir = args.remove(index + 1);
            args.remove(index);
            Some(std::path::PathBuf::from(dir))
        }
        Some(_) => return Err(usage("--save needs a folder: --save tests/fixtures")),
        None => None,
    };
    let command = args.first().map(String::as_str);
    if !matches!(command, Some("stats" | "peek" | "send")) {
        return Err(usage(format!("unknown command `{}`", command.unwrap_or_default())));
    }
    // Check the arguments before connecting.
    let send = if Some("send") == command {
        let (Some(class), Some(body)) = (args.get(1), args.get(2)) else {
            return Err(usage(
                r#"send needs a PHP class and a JSON body: send 'App\Message\Sum' '{"a":1,"b":2}'"#,
            ));
        };
        serde_json::from_str::<serde_json::Value>(body)
            .map_err(|error| usage(format!("the body is not JSON ({error}): quote it, '{{\"a\":1}}'")))?;
        Some((class.clone(), body.clone()))
    } else {
        None
    };
    let transport = crab_worker::connect(&dsn).await?;
    println!("transport  {}\n", crab_worker::redact(&dsn));

    match command {
        Some("stats") => print_stats(transport.stats().await?),
        Some("peek") => {
            let limit = match args.get(1) {
                Some(limit) => limit
                    .parse()
                    .map_err(|_| usage(format!("peek takes a number of messages, not `{limit}`")))?,
                None => 10,
            };
            let peeked = transport.peek(limit).await?;
            print_peeked(&peeked);
            if let Some(dir) = save {
                save_fixtures(&dir, &peeked)?;
            }
        }
        Some("send") => {
            let (class, body) = send.expect("checked above");
            transport
                .send(&crab_worker::Envelope::json(&class, body.as_str()))
                .await?;
            println!("sent  {class}  {body}");
        }
        _ => unreachable!("checked above"),
    }

    Ok(())
}

fn print_stats(stats: Stats) {
    let show = |count: Option<u64>| count.map_or_else(|| "n/a".to_owned(), |count| count.to_string());

    println!("ready        {:>8}", show(stats.ready));
    println!("delayed      {:>8}", show(stats.delayed));
    println!("in progress  {:>8}", show(stats.in_progress));
}

fn print_peeked(messages: &[Peeked]) {
    if messages.is_empty() {
        println!("no message");
        return;
    }

    for message in messages {
        let envelope = &message.envelope;
        println!(
            "{}  {}  retries {}  {}",
            message.id,
            envelope.message_type().unwrap_or("(no type)"),
            envelope.retry_count(),
            message.state,
        );
        println!("    {}\n", shorten(envelope.body(), 300));
    }
}

/// One file per message type, `App.Message.Sum.json`, for `testing::assert_decodes`.
fn save_fixtures(dir: &std::path::Path, messages: &[Peeked]) -> Result<(), Failure> {
    let failed = |error: std::io::Error| usage(format!("cannot write to {}: {error}", dir.display()));
    std::fs::create_dir_all(dir).map_err(failed)?;
    for message in messages {
        let Some(message_type) = message.envelope.message_type() else {
            continue;
        };
        let Ok(body) = serde_json::from_str::<serde_json::Value>(message.envelope.body()) else {
            continue;
        };
        let path = dir.join(format!("{}.json", message_type.replace('\\', ".")));
        let pretty = serde_json::to_string_pretty(&body).unwrap_or_default();
        std::fs::write(&path, pretty + "\n").map_err(failed)?;
        println!("saved  {}", path.display());
    }
    Ok(())
}

fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

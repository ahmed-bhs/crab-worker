//! Looks into a Symfony Messenger transport or a Laravel queue, and sends to it.
//!
//! ```text
//! crab-worker stats              # ready, delayed and in-progress messages
//! crab-worker peek [N]           # the next N messages (10 by default)
//! crab-worker --dsn <DSN> stats  # another DSN than $CRAB_WORKER_DSN
//! ```

use std::process::ExitCode;

use crab_worker::{Inspect, Peeked, Stats};

const USAGE: &str = "\
Looks into a Symfony Messenger transport or a Laravel queue without consuming
anything, and sends messages to it.

Usage:
  crab-worker [--dsn <DSN>] stats
  crab-worker [--dsn <DSN>] peek [N]
  crab-worker [--dsn <DSN>] send <PHP class> <JSON body>

The DSN defaults to $CRAB_WORKER_DSN. Symfony: doctrine://, amqp://, redis://
(doctrine:// also reads $DATABASE_URL). Laravel: laravel://redis, laravel://database
or laravel:// (QUEUE_CONNECTION), with Laravel's .env variables (REDIS_HOST, DB_HOST...).

Exit codes: 0 success, 64 wrong command line, 65 bad data, 69 broker unreachable,
75 temporary failure, 78 configuration error.";

/// Exit code of a wrong command line (`sysexits.h`); the others come from [`crab_worker::Error::exit_code`].
const EXIT_USAGE: u8 = 64;

enum Failure {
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

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    // Warnings (a misspelled DSN option…) on stderr; more with RUST_LOG=debug.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()))
        .with_writer(std::io::stderr)
        .without_time()
        .with_target(false)
        .init();

    match run(std::env::args().skip(1).collect()).await {
        Ok(()) => ExitCode::SUCCESS,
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

async fn run(mut args: Vec<String>) -> Result<(), Failure> {
    if args.is_empty() || args.iter().any(|arg| matches!(arg.as_str(), "-h" | "--help" | "help")) {
        println!("{USAGE}");
        return Ok(());
    }

    let dsn = match args.iter().position(|arg| arg == "--dsn") {
        Some(index) if index + 1 < args.len() => {
            let dsn = args.remove(index + 1);
            args.remove(index);
            dsn
        }
        Some(_) => return Err(usage("--dsn needs a value: --dsn redis://localhost:6379/rust")),
        None => std::env::var("CRAB_WORKER_DSN").map_err(|_| {
            crab_worker::Error::Config(
                "CRAB_WORKER_DSN is not set: export it from Symfony's or Laravel's .env, or pass --dsn <DSN>".into(),
            )
        })?,
    };

    let command = args.first().map(String::as_str);
    if !matches!(command, Some("stats" | "peek" | "send")) {
        return Err(usage(format!("unknown command `{}`", command.unwrap_or_default())));
    }
    // Check the arguments before connecting.
    let send = if command == Some("send") {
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
            print_peeked(&transport.peek(limit).await?);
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

fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

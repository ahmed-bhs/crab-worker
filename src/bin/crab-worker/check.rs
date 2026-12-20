//! `crab-worker check`: everything the worker needs, tested at once, with the fix of what is wrong.

use std::collections::BTreeMap;
use std::path::Path;

use crab_worker::env::{Framework, Loaded};
use crab_worker::laravel::{FailedJobsConfig, LaravelConfig};
use crab_worker::{AnyTransport, Error, Inspect, RetryPolicy, Sender, database, redact};

/// Waiting messages whose format is checked.
const SAMPLE: usize = 20;

const NO_DSN_SYMFONY: &str = "add CRAB_WORKER_DSN=redis://localhost:6379/rust to .env, and a transport that uses it in \
                              config/packages/messenger.yaml";
const NO_DSN_LARAVEL: &str = "add CRAB_WORKER_DSN=laravel://?queue=rust to .env, and send jobs with ->onQueue('rust')";

enum Status {
    Ok,
    /// Nothing to check, or not possible here.
    Skipped,
    Warning,
    /// The worker cannot work: the process ends with this exit code.
    Failed(u8),
}

struct Line {
    status: Status,
    subject: &'static str,
    detail: String,
    fix: Option<String>,
}

impl Line {
    fn new(status: Status, subject: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            subject,
            detail: detail.into(),
            fix: None,
        }
    }

    fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    fn error(subject: &'static str, error: &Error) -> Self {
        let fix = match error {
            Error::Config(_) => "correct it in the PHP app's .env",
            _ => error.hint(),
        };
        Self::new(Status::Failed(error.exit_code()), subject, error.to_string()).fix(fix)
    }

    fn print(&self) {
        let status = match self.status {
            Status::Ok => "ok",
            Status::Skipped => "-",
            Status::Warning => "warn",
            Status::Failed(_) => "FAIL",
        };
        println!("{status:<5} {:<13} {}", self.subject, self.detail);
        if let Some(fix) = &self.fix {
            println!("{:<19} fix: {fix}", "");
        }
    }
}

/// Runs every check, prints them, and gives the exit code: 0, or the first failure's.
pub(crate) async fn run(dsn: Option<String>, app_dir: &Path, app: &Loaded) -> u8 {
    // The services at the same time: an unreachable one takes up to 10 s to say so.
    let (queue, database, failed_jobs, back) = tokio::join!(
        queue(dsn.as_deref(), app.framework),
        app_database(),
        failed_jobs(dsn.as_deref()),
        back_to_php(),
    );
    let mut lines = vec![application(app_dir, app)];
    lines.extend(queue);
    lines.extend(messenger_config(app_dir, app.framework));
    lines.push(retries());
    lines.push(database);
    lines.extend(failed_jobs);
    lines.push(back);

    for line in &lines {
        line.print();
    }
    let count = |wanted: fn(&Status) -> bool| lines.iter().filter(|line| wanted(&line.status)).count();
    let failures = count(|status| matches!(status, Status::Failed(_)));
    let warnings = count(|status| matches!(status, Status::Warning));
    println!(
        "\n{}",
        match (failures, warnings) {
            (0, 0) => "ready".to_owned(),
            (0, warnings) => format!("ready, {warnings} warning(s)"),
            (failures, warnings) => format!("not ready: {failures} problem(s), {warnings} warning(s)"),
        }
    );

    lines
        .iter()
        .find_map(|line| match line.status {
            Status::Failed(code) => Some(code),
            _ => None,
        })
        .unwrap_or(0)
}

fn application(app_dir: &Path, app: &Loaded) -> Line {
    let Some(framework) = app.framework else {
        return Line::new(
            Status::Warning,
            "app",
            format!(
                "no PHP app in `{}`: only the variables already set are used",
                app_dir.display()
            ),
        )
        .fix("run it from the PHP app's folder, or set CRAB_WORKER_APP_DIR");
    };
    let name = match framework {
        Framework::Symfony => "Symfony",
        Framework::Laravel => "Laravel",
        _ => "a .env file, neither Symfony's nor Laravel's",
    };
    let files: Vec<String> = app.files.iter().map(|file| file.display().to_string()).collect();
    Line::new(Status::Ok, "app", format!("{name} ({})", files.join(", ")))
}

/// The queue Rust reads, and the format of what waits there.
async fn queue(dsn: Option<&str>, framework: Option<Framework>) -> Vec<Line> {
    const QUEUE: &str = "queue";

    let Some(dsn) = dsn else {
        let fix = match framework {
            Some(Framework::Laravel) => NO_DSN_LARAVEL,
            _ => NO_DSN_SYMFONY,
        };
        return vec![Line::new(Status::Failed(78), QUEUE, "CRAB_WORKER_DSN is not set").fix(fix)];
    };
    let laravel = dsn.starts_with("laravel://");
    match framework {
        Some(Framework::Laravel) if !laravel => {
            return vec![
                Line::new(
                    Status::Failed(78),
                    QUEUE,
                    "CRAB_WORKER_DSN is a Symfony DSN, in a Laravel app",
                )
                .fix("CRAB_WORKER_DSN=laravel://?queue=rust"),
            ];
        }
        Some(Framework::Symfony) if laravel => {
            return vec![
                Line::new(
                    Status::Failed(78),
                    QUEUE,
                    "CRAB_WORKER_DSN is a Laravel DSN, in a Symfony app",
                )
                .fix("CRAB_WORKER_DSN=redis://localhost:6379/rust, or doctrine://, or amqp://"),
            ];
        }
        _ => {}
    }

    let transport = match crab_worker::connect(dsn).await {
        Ok(transport) => transport,
        Err(error) => return vec![Line::error(QUEUE, &error)],
    };
    let stats = match transport.stats().await {
        Ok(stats) => stats,
        Err(error) => {
            return vec![Line::error(QUEUE, &error).fix(if laravel {
                "php artisan migrate creates the jobs table"
            } else {
                "php bin/console messenger:setup-transports creates it"
            })];
        }
    };
    let count = |count: Option<u64>| count.map_or_else(|| "?".to_owned(), |count| count.to_string());
    vec![
        Line::new(
            Status::Ok,
            QUEUE,
            format!(
                "{}: {} ready, {} delayed, {} in progress",
                redact(dsn),
                count(stats.ready),
                count(stats.delayed),
                count(stats.in_progress)
            ),
        ),
        messages(&transport).await,
    ]
}

async fn messages(transport: &AnyTransport) -> Line {
    const MESSAGES: &str = "messages";

    let waiting = match transport.peek(SAMPLE).await {
        Ok(waiting) => waiting,
        Err(Error::Unsupported(_)) => {
            return Line::new(
                Status::Skipped,
                MESSAGES,
                "RabbitMQ cannot show them without consuming them",
            );
        }
        Err(error) => return Line::error(MESSAGES, &error),
    };
    if waiting.is_empty() {
        return Line::new(Status::Skipped, MESSAGES, "none waiting: send one to check its format");
    }

    let mut classes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unreadable = 0;
    for message in &waiting {
        match message.envelope.message_type() {
            Some(class) if serde_json::from_str::<serde_json::Value>(message.envelope.body()).is_ok() => {
                *classes.entry(class).or_default() += 1;
            }
            _ => unreadable += 1,
        }
    }
    if unreadable > 0 {
        return Line::new(
            Status::Failed(65),
            MESSAGES,
            format!(
                "{unreadable} of {} are not JSON with their class: Rust would reject them",
                waiting.len()
            ),
        )
        .fix("on the transport: `serializer: messenger.transport.symfony_serializer`, then send them again");
    }
    let classes: Vec<String> = classes
        .iter()
        .map(|(class, count)| format!("{class} ({count})"))
        .collect();
    Line::new(Status::Ok, MESSAGES, format!("readable: {}", classes.join(", ")))
}

/// Symfony's own configuration. Read as text: what it says may also come from elsewhere, so only warnings.
fn messenger_config(app_dir: &Path, framework: Option<Framework>) -> Option<Line> {
    const MESSENGER: &str = "messenger";

    if framework != Some(Framework::Symfony) {
        return None;
    }
    let packages = app_dir.join("config/packages");
    let files = ["messenger.yaml", "messenger.yml", "messenger.php"];
    let Some((path, text)) = files.iter().find_map(|file| {
        let path = packages.join(file);
        std::fs::read_to_string(&path).ok().map(|text| (path, text))
    }) else {
        return Some(Line::new(
            Status::Skipped,
            MESSENGER,
            format!("no messenger file in {}", packages.display()),
        ));
    };
    let path = path.display();
    let text: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with(['#', '/']))
        .collect::<Vec<_>>()
        .join("\n");

    Some(if !text.contains("CRAB_WORKER_DSN") {
        Line::new(
            Status::Warning,
            MESSENGER,
            format!("{path} has no transport on CRAB_WORKER_DSN"),
        )
        .fix("add one: dsn: '%env(CRAB_WORKER_DSN)%', and route the messages for Rust to it")
    } else if !text.contains("symfony_serializer") {
        Line::new(
            Status::Warning,
            MESSENGER,
            format!("{path} does not use Symfony's JSON serializer: Rust cannot read PHP's own format"),
        )
        .fix("on that transport: `serializer: messenger.transport.symfony_serializer`")
    } else {
        Line::new(
            Status::Ok,
            MESSENGER,
            format!("{path} has the transport and its JSON serializer"),
        )
    })
}

fn retries() -> Line {
    match RetryPolicy::from_env() {
        Ok(policy) => Line::new(
            Status::Ok,
            "retries",
            format!(
                "{}, the first after {:?}, then x{}",
                policy.max_retries, policy.delay, policy.multiplier
            ),
        ),
        Err(error) => Line::error("retries", &error),
    }
}

/// The database of the handlers that use one.
async fn app_database() -> Line {
    const DATABASE: &str = "database";

    let url = match database::url() {
        Ok(url) => url,
        Err(error) => {
            return Line::new(
                Status::Skipped,
                DATABASE,
                format!("{error} (only for handlers that use it)"),
            );
        }
    };
    match ping(&url, "SELECT 1").await {
        Ok(()) => Line::new(Status::Ok, DATABASE, redact(&url)),
        Err(error @ Error::Config(_)) => Line::new(Status::Warning, DATABASE, error.to_string()),
        Err(error) => Line::error(DATABASE, &error),
    }
}

/// Laravel's `failed_jobs` table, where Rust records the jobs it gives up.
async fn failed_jobs(dsn: Option<&str>) -> Option<Line> {
    const FAILED_JOBS: &str = "failed jobs";

    // A wrong DSN is reported by the queue's check.
    let config = LaravelConfig::from_dsn(dsn.filter(|dsn| dsn.starts_with("laravel://"))?).ok()?;
    let Some(FailedJobsConfig { url, table, .. }) = config.failed_jobs else {
        return Some(
            Line::new(
                Status::Warning,
                FAILED_JOBS,
                "only logged: no database crab-worker can record them in",
            )
            .fix("DB_CONNECTION=pgsql, mysql or mariadb"),
        );
    };
    Some(match ping(&url, &format!("SELECT count(*) FROM {table}")).await {
        Ok(()) => Line::new(Status::Ok, FAILED_JOBS, format!("recorded in {table}")),
        Err(error @ Error::Config(_)) => Line::new(Status::Warning, FAILED_JOBS, error.to_string()),
        Err(error @ Error::Connect { .. }) => Line::error(FAILED_JOBS, &error),
        Err(error) => Line::error(FAILED_JOBS, &error).fix("php artisan make:queue-failed-table, then migrate"),
    })
}

async fn ping(url: &str, sql: &str) -> crab_worker::Result<()> {
    if url.starts_with("mysql") || url.starts_with("mariadb") {
        #[cfg(feature = "mysql")]
        {
            let pool = database::mysql_from_url(url, 1).await?;
            crab_worker::sqlx::query(sql).execute(&pool).await?;
            return Ok(());
        }
        #[cfg(not(feature = "mysql"))]
        return Err(Error::Config(
            "not checked: this crab-worker command was installed without MySQL, add --all-features".into(),
        ));
    }
    let pool = database::postgres_from_url(url, 1).await?;
    crab_worker::sqlx::query(sql).execute(&pool).await?;
    Ok(())
}

/// Where `Sender::from_env()` sends messages back.
async fn back_to_php() -> Line {
    const BACK: &str = "back to PHP";

    let dsn = match Sender::php_dsn() {
        Ok(dsn) => dsn,
        Err(error) => {
            return Line::new(
                Status::Warning,
                BACK,
                format!("{error} (only for handlers that use Sender)"),
            );
        }
    };
    match Sender::connect(&dsn).await {
        Ok(_) => Line::new(Status::Ok, BACK, redact(&dsn)),
        Err(error @ Error::Config(_)) => Line::new(
            Status::Warning,
            BACK,
            format!("{error} (only for handlers that use Sender)"),
        ),
        Err(error) => Line::error(BACK, &error),
    }
}

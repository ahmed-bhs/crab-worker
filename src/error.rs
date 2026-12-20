// With some transports left out, parts of the error plumbing go unused.
#![cfg_attr(
    not(all(feature = "postgres", feature = "amqp", feature = "redis")),
    allow(dead_code, unused_variables)
)]

use std::fmt;

use crate::BoxError;

/// Errors raised by a transport, a connection or the configuration.
///
/// Each error has a stable [`code`](Self::code), a [`hint`](Self::hint) on how to fix it, and
/// an [`exit_code`](Self::exit_code) for the worker's process. The message names the broker,
/// the operation and, for connections, the address (never the password).
///
/// Errors raised by your handlers are not of this type: see [`HandlerError`](crate::HandlerError).
/// All codes are listed in `docs/errors.md`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The DSN, an option or an environment variable is wrong. Restarting will not help.
    #[error("{0}")]
    Config(String),

    /// The broker or the database cannot be reached: down, wrong address, wrong credentials.
    #[error("cannot connect to {service} at {target}: {source}")]
    Connect {
        service: Service,
        /// The address, password removed.
        target: String,
        source: BoxError,
    },

    /// An operation on a connected broker or database failed.
    #[error("{service}: cannot {operation}: {source}")]
    Transport {
        service: Service,
        operation: String,
        source: BoxError,
    },

    /// The broker closed the connection while the worker was using it.
    #[error("the {0} connection was closed by the broker")]
    ConnectionClosed(Service),

    /// The transport cannot do this.
    #[error("{0}")]
    Unsupported(&'static str),

    /// A value could not be written or read as JSON.
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),

    #[cfg(feature = "amqp")]
    #[error("RabbitMQ: {0}")]
    Amqp(#[from] lapin::Error),

    #[cfg(feature = "redis")]
    #[error("Redis: {0}")]
    Redis(#[from] redis::RedisError),
}

/// The broker or database an error comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Service {
    PostgreSql,
    MySql,
    RabbitMq,
    Redis,
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PostgreSql => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::RabbitMq => "RabbitMQ",
            Self::Redis => "Redis",
        })
    }
}

impl Error {
    /// A stable identifier, for logs, alerts and `docs/errors.md`.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "config",
            Self::Connect { .. } => "connect",
            Self::ConnectionClosed(_) => "connection_closed",
            Self::Unsupported(_) => "unsupported",
            Self::Json(_) => "json",
            Self::Transport { .. } => "transport",
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::Database(_) => "transport",
            #[cfg(feature = "amqp")]
            Self::Amqp(_) => "transport",
            #[cfg(feature = "redis")]
            Self::Redis(_) => "transport",
        }
    }

    /// What to check first.
    #[must_use]
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Config(_) => "fix the DSN or the environment variable named above; restarting will not help",
            Self::Connect { .. } => {
                "check that the service is running and reachable from this machine, and the host, port, user and \
                 password of the DSN (docker compose up -d starts the local ones)"
            }
            Self::ConnectionClosed(_) => {
                "the broker restarted or dropped the connection; the worker connects again by itself, and stops if \
                 the broker stays away"
            }
            Self::Unsupported(_) => "use the alternative given in the message",
            Self::Json(_) => {
                "the message is not what Symfony's serializer writes: check `serializer: \
                 messenger.transport.symfony_serializer` on the transport"
            }
            _ => {
                "the broker refused or lost the operation; if it keeps failing, check its logs and its free disk and memory"
            }
        }
    }

    /// The broker or the database is unreachable, restarting, or dropped the connection: the same
    /// operation may work in a moment. False for what waiting does not fix, such as a missing
    /// table or a wrong option.
    #[must_use]
    pub fn is_connection_lost(&self) -> bool {
        match self {
            Self::Connect { .. } | Self::ConnectionClosed(_) => true,
            Self::Transport { source, .. } => is_lost(&**source),
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Self::Database(source) => is_lost(source),
            #[cfg(feature = "amqp")]
            Self::Amqp(source) => is_lost(source),
            #[cfg(feature = "redis")]
            Self::Redis(source) => is_lost(source),
            _ => false,
        }
    }

    /// The process exit code that fits, from BSD's `sysexits.h`, which supervisors understand:
    /// 78 configuration, 69 service unavailable, 75 temporary failure, 65 bad data.
    ///
    /// ```no_run
    /// # async fn run() -> crab_worker::Result<()> { Ok(()) }
    /// # #[tokio::main] async fn main() -> std::process::ExitCode {
    /// if let Err(error) = run().await {
    ///     eprintln!("error[{}]: {error}\n  hint: {}", error.code(), error.hint());
    ///     return std::process::ExitCode::from(error.exit_code());
    /// }
    /// # std::process::ExitCode::SUCCESS }
    /// ```
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Config(_) => 78,
            Self::Connect { .. } => 69,
            Self::Json(_) => 65,
            Self::Unsupported(_) => 64,
            _ => 75,
        }
    }

    pub(crate) fn connect(service: Service, target: &str, source: impl Into<BoxError>) -> Self {
        Self::Connect {
            service,
            target: redact(target),
            source: source.into(),
        }
    }
}

fn is_lost(source: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if let Some(error) = source.downcast_ref::<sqlx::Error>() {
        return match error {
            // Protocol: a connection cut in the middle of its handshake reads as nonsense, not as closed.
            sqlx::Error::Io(_)
            | sqlx::Error::Protocol(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::WorkerCrashed => true,
            // SQLSTATE: connection exceptions, server stopping or starting, too many connections.
            sqlx::Error::Database(error) => error
                .code()
                .is_some_and(|code| code.starts_with("08") || matches!(&*code, "57P01" | "57P02" | "57P03" | "53300")),
            _ => false,
        };
    }
    #[cfg(feature = "amqp")]
    if let Some(error) = source.downcast_ref::<lapin::Error>() {
        use lapin::ErrorKind;
        return matches!(
            error.kind(),
            ErrorKind::IOError(_)
                | ErrorKind::InvalidChannelState(..)
                | ErrorKind::InvalidConnectionState(_)
                | ErrorKind::MissingHeartbeatError
        );
    }
    #[cfg(feature = "redis")]
    if let Some(error) = source.downcast_ref::<redis::RedisError>() {
        use redis::ErrorKind;
        return matches!(
            error.kind(),
            ErrorKind::IoError
                | ErrorKind::BusyLoadingError
                | ErrorKind::MasterDown
                | ErrorKind::ReadOnly
                | ErrorKind::TryAgain
        );
    }
    let _ = source;
    false
}

/// How long a connection may take before the broker counts as unreachable.
pub(crate) const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Connects within [`CONNECT_TIMEOUT`], so that an unreachable host fails instead of hanging.
pub(crate) async fn connect_within<T, E: Into<BoxError>>(
    service: Service,
    target: &str,
    connecting: impl Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
        Ok(Ok(connected)) => Ok(connected),
        Ok(Err(error)) => Err(Error::connect(service, target, error)),
        Err(_elapsed) => Err(Error::connect(
            service,
            target,
            format!("no answer within {} s", CONNECT_TIMEOUT.as_secs()),
        )),
    }
}

/// Names the operation of a failed broker call: `Redis: cannot read the stream "orders": …`.
pub(crate) trait Context<T> {
    fn context(self, service: Service, operation: impl FnOnce() -> String) -> Result<T>;
}

impl<T, E: Into<Error>> Context<T> for std::result::Result<T, E> {
    fn context(self, service: Service, operation: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|error| match error.into() {
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            Error::Database(source) => Error::Transport {
                service,
                operation: operation(),
                source: source.into(),
            },
            #[cfg(feature = "amqp")]
            Error::Amqp(source) => Error::Transport {
                service,
                operation: operation(),
                source: source.into(),
            },
            #[cfg(feature = "redis")]
            Error::Redis(source) => Error::Transport {
                service,
                operation: operation(),
                source: source.into(),
            },
            other => {
                let _ = service;
                other
            }
        })
    }
}

/// `scheme://user:***@host/path`: the URL without its password, for messages and logs.
#[must_use]
pub fn redact(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut parsed) if parsed.password().is_some() => {
            let _ = parsed.set_password(Some("***"));
            parsed.to_string()
        }
        Ok(_) => url.to_owned(),
        // Not a URL: show its scheme only, it may hold a password.
        Err(_) => url
            .split_once("://")
            .map_or_else(|| "(not a URL)".to_owned(), |(scheme, _)| format!("{scheme}://…")),
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn a_connection_cut_during_its_handshake_is_lost() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("postgres://u:p@{}/db", server.local_addr().unwrap());
        // Reads the first request, then closes without an answer.
        tokio::spawn(async move {
            let (mut client, _) = server.accept().await.unwrap();
            tokio::io::AsyncReadExt::read(&mut client, &mut [0; 64]).await.unwrap();
        });

        let error = <sqlx::PgConnection as sqlx::Connection>::connect(&url)
            .await
            .unwrap_err();

        assert!(Error::from(error).is_connection_lost());
    }

    #[test]
    fn redacts_the_password() {
        assert_eq!(
            redact("redis://:s3cret@cache:6379/orders"),
            "redis://:***@cache:6379/orders"
        );
        assert_eq!(redact("amqp://guest:guest@mq/%2f/rust"), "amqp://guest:***@mq/%2f/rust");
        assert_eq!(redact("redis://cache:6379"), "redis://cache:6379");
        assert_eq!(redact("doctrine://default"), "doctrine://default");
    }

    #[test]
    fn connection_errors_name_the_service_without_the_password() {
        let error = Error::connect(Service::Redis, "redis://:s3cret@cache:6379", "Connection refused");

        assert_eq!(
            error.to_string(),
            "cannot connect to Redis at redis://:***@cache:6379: Connection refused"
        );
        assert_eq!(error.code(), "connect");
        assert_eq!(error.exit_code(), 69);
    }

    #[test]
    fn configuration_errors_exit_with_78() {
        let error = Error::Config("CRAB_WORKER_DSN is not set".into());

        assert_eq!(error.code(), "config");
        assert_eq!(error.exit_code(), 78);
    }
}

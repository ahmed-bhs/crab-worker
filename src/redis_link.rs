//! Connections to Redis, shared by the Symfony and Laravel transports.

use std::time::Duration;

use redis::aio::{ConnectionManager, ConnectionManagerConfig, MultiplexedConnection};
use redis::{Client, FromRedisValue};

use crate::error::{CONNECT_TIMEOUT, Service, connect_within};
use crate::{Error, Result};

/// One attempt to connect again. Short: while a host restarts, an attempt may wait for an
/// address that will never answer, when the next one would succeed.
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) fn client(url: &str) -> Result<Client> {
    Client::open(url).map_err(|error| Error::Config(format!("invalid Redis URL {}: {error}", crate::redact(url))))
}

/// The connection for quick commands; it opens another one by itself when it is lost.
pub(crate) async fn writer(client: &Client, url: &str) -> Result<ConnectionManager> {
    // Without these limits, a lost host blocks every command for minutes.
    let config = ConnectionManagerConfig::new()
        .set_connection_timeout(RECONNECT_TIMEOUT)
        .set_response_timeout(CONNECT_TIMEOUT)
        .set_number_of_retries(1);
    connect_within(Service::Redis, url, client.get_connection_manager_with_config(config)).await
}

/// The connection for blocking reads, which would hold up the other commands.
pub(crate) struct BlockingReader {
    client: Client,
    url: String,
    /// `None` after it was lost: the next read opens another.
    connection: Option<MultiplexedConnection>,
}

impl BlockingReader {
    pub(crate) async fn connect(client: Client, url: &str) -> Result<Self> {
        let connection = connect_within(Service::Redis, url, client.get_multiplexed_async_connection()).await?;
        Ok(Self {
            client,
            url: url.to_owned(),
            connection: Some(connection),
        })
    }

    /// Runs a command that Redis may answer after `block`; zero means it may wait forever.
    pub(crate) async fn query<T: FromRedisValue>(&mut self, command: &redis::Cmd, block: Duration) -> Result<T> {
        let mut connection = if let Some(connection) = &self.connection {
            connection.clone()
        } else {
            let opening = self.client.get_multiplexed_async_connection();
            match tokio::time::timeout(RECONNECT_TIMEOUT, opening).await {
                Ok(Ok(connection)) => connection,
                Ok(Err(error)) => return Err(Error::connect(Service::Redis, &self.url, error)),
                Err(_elapsed) => {
                    let reason = format!("no answer within {} s", RECONNECT_TIMEOUT.as_secs());
                    return Err(Error::connect(Service::Redis, &self.url, reason));
                }
            }
        };
        self.connection = Some(connection.clone());

        let reading = command.query_async(&mut connection);
        let reply = if block.is_zero() {
            reading.await.map_err(Error::from)
        } else {
            // No answer well after that: the host is gone without closing the connection, which
            // no error would ever tell.
            match tokio::time::timeout(block + CONNECT_TIMEOUT, reading).await {
                Ok(reply) => reply.map_err(Error::from),
                Err(_elapsed) => Err(Error::ConnectionClosed(Service::Redis)),
            }
        };
        if reply.is_err() {
            self.connection = None;
        }
        reply
    }
}

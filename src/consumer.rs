use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::envelope::normalize_type;
use crate::{Delivery, Envelope, HandlerError, HandlerResult, Message, Result, RetryPolicy, Transport};

type BoxFuture = Pin<Box<dyn Future<Output = HandlerResult> + Send>>;
type Route = Arc<dyn Fn(Envelope) -> BoxFuture + Send + Sync>;

/// Receives messages from a [`Transport`] and sends each one to the handler of its type.
///
/// After the handler:
/// - `Ok(())` acknowledges the message (removed from the transport);
/// - [`HandlerError::Retry`], or a panic, delivers it again later, following the
///   [`retry_policy`](Self::retry_policy); once its retries are used up, it is rejected;
/// - [`HandlerError::Reject`] removes it.
///
/// A message whose body does not decode, or whose type has no handler and no
/// [`fallback`](Self::fallback), is rejected, as a Symfony worker rejects a message it cannot decode.
pub struct Consumer<T: Transport> {
    transport: Arc<T>,
    router: Router,
    concurrency: usize,
}

struct Router {
    routes: HashMap<String, Route>,
    fallback: Option<Route>,
    retry: RetryPolicy,
    counts: Counts,
}

/// What the worker did, logged when it stops.
#[derive(Default)]
struct Counts {
    handled: AtomicU64,
    retried: AtomicU64,
    rejected: AtomicU64,
}

impl<T: Transport + std::fmt::Debug> std::fmt::Debug for Consumer<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut message_types: Vec<_> = self.router.routes.keys().collect();
        message_types.sort();

        f.debug_struct("Consumer")
            .field("transport", &self.transport)
            .field("message_types", &message_types)
            .field("fallback", &self.router.fallback.is_some())
            .field("retry", &self.router.retry)
            .field("concurrency", &self.concurrency)
            .finish()
    }
}

impl<T: Transport> Consumer<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport: Arc::new(transport),
            router: Router {
                routes: HashMap::new(),
                fallback: None,
                retry: RetryPolicy::default(),
                counts: Counts::default(),
            },
            concurrency: 1,
        }
    }

    /// Handles the messages whose PHP class is `message_type` (for example `App\Message\Sum`),
    /// after decoding their JSON body into `M`.
    #[must_use]
    pub fn handle<M, F, Fut>(mut self, message_type: &str, handler: F) -> Self
    where
        M: DeserializeOwned + Send + 'static,
        F: Fn(M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let route: Route = Arc::new(move |envelope: Envelope| {
            let handler = Arc::clone(&handler);
            Box::pin(async move {
                let message: M = envelope.decode().map_err(|error| {
                    HandlerError::reject(format!(
                        "the body does not match the Rust type `{}`: {error}. Compare the PHP class and the \
                         struct; `crab-worker peek` shows the JSON Symfony sent",
                        std::any::type_name::<M>()
                    ))
                })?;
                handler(message).await
            })
        });

        self.router
            .routes
            .insert(normalize_type(message_type).to_owned(), route);
        self
    }

    /// Handles the messages of type `M`, whose PHP class is [`Message::TYPE`].
    ///
    /// ```no_run
    /// # use crab_worker::{Consumer, HandlerResult, Message, Transport};
    /// # #[derive(serde::Deserialize)] struct Sum { a: i64, b: i64 }
    /// # impl Message for Sum { const TYPE: &'static str = r"App\Message\Sum"; }
    /// async fn sum(message: Sum) -> HandlerResult {
    ///     println!("{}", message.a + message.b);
    ///     Ok(())
    /// }
    /// # fn wire<T: Transport>(consumer: Consumer<T>) -> Consumer<T> {
    /// consumer.route(sum)
    /// # }
    /// ```
    #[must_use]
    pub fn route<M, F, Fut>(self, handler: F) -> Self
    where
        M: Message + DeserializeOwned,
        F: Fn(M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        self.handle(M::TYPE, handler)
    }

    /// Like [`route`](Self::route), for a handler that needs services: a database pool, an HTTP
    /// client... `state` is cloned for each message, so keep it cheap to clone (a pool, an `Arc`).
    ///
    /// ```no_run
    /// # use crab_worker::{Consumer, HandlerResult, Message, Transport};
    /// # #[derive(serde::Deserialize)] struct OrderPlaced { order_id: i64 }
    /// # impl Message for OrderPlaced { const TYPE: &'static str = r"App\Message\OrderPlaced"; }
    /// #[derive(Clone)]
    /// struct Services { /* db: PgPool, http: reqwest::Client, ... */ }
    ///
    /// async fn order_placed(services: Services, message: OrderPlaced) -> HandlerResult {
    ///     Ok(())
    /// }
    /// # fn wire<T: Transport>(consumer: Consumer<T>, services: Services) -> Consumer<T> {
    /// consumer.route_with(services, order_placed)
    /// # }
    /// ```
    #[must_use]
    pub fn route_with<S, M, F, Fut>(self, state: S, handler: F) -> Self
    where
        S: Clone + Send + Sync + 'static,
        M: Message + DeserializeOwned,
        F: Fn(S, M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        self.handle(M::TYPE, move |message: M| handler(state.clone(), message))
    }

    /// Handles, as raw envelopes, the messages that no [`handle`](Self::handle) matched.
    #[must_use]
    pub fn fallback<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(Envelope) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.router.fallback = Some(Arc::new(move |envelope: Envelope| {
            let handler = Arc::clone(&handler);
            Box::pin(async move { handler(envelope).await })
        }));
        self
    }

    /// How many messages are handled at the same time. Default: 1, so messages are handled in order.
    #[must_use]
    pub fn concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = concurrency.max(1);
        self
    }

    /// How failed messages are retried. Default: Symfony's, 3 retries after 1 s, 2 s and 4 s.
    #[must_use]
    pub fn retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.router.retry = policy;
        self
    }

    /// Consumes until the transport fails.
    pub async fn run(self) -> Result<()> {
        self.run_until(std::future::pending()).await
    }

    /// Consumes until `shutdown` completes, then waits for the messages being handled.
    ///
    /// Returns the transport's error if receiving fails; the caller decides whether to reconnect
    /// or to exit and let a supervisor restart the worker.
    pub async fn run_until(self, shutdown: impl Future<Output = ()>) -> Result<()> {
        let semaphore = Arc::new(Semaphore::new(self.concurrency));
        let mut message_types: Vec<&str> = self.router.routes.keys().map(String::as_str).collect();
        message_types.sort_unstable();
        tracing::info!(
            message_types = %message_types.join(", "),
            fallback = self.router.fallback.is_some(),
            concurrency = self.concurrency,
            max_retries = self.router.retry.max_retries,
            "worker started: handling {} message type(s), {} at a time",
            message_types.len(),
            self.concurrency,
        );
        if message_types.is_empty() && self.router.fallback.is_none() {
            tracing::warn!(
                "no handler registered: every message will be rejected. Add one with .route(..) or .handle(..)"
            );
        }
        let router = Arc::new(self.router);
        let mut tasks = JoinSet::new();
        tokio::pin!(shutdown);

        let result = loop {
            while let Some(finished) = tasks.try_join_next() {
                log_task_failure(finished);
            }

            let permit = tokio::select! {
                biased;
                () = &mut shutdown => break Ok(()),
                permit = Arc::clone(&semaphore).acquire_owned() => match permit {
                    Ok(permit) => permit,
                    // Never happens: the semaphore is not closed while the loop runs.
                    Err(_closed) => break Ok(()),
                },
            };

            let delivery = tokio::select! {
                biased;
                () = &mut shutdown => break Ok(()),
                delivery = self.transport.receive() => match delivery {
                    Ok(delivery) => delivery,
                    Err(error) => {
                        tracing::error!(
                            code = error.code(),
                            exit_code = error.exit_code(),
                            hint = error.hint(),
                            "the worker stops, it cannot receive messages: {error}"
                        );
                        break Err(error);
                    }
                },
            };

            let transport = Arc::clone(&self.transport);
            let router = Arc::clone(&router);
            tasks.spawn(async move {
                router.process(&*transport, delivery).await;
                drop(permit);
            });
        };

        while let Some(finished) = tasks.try_join_next() {
            log_task_failure(finished);
        }
        if !tasks.is_empty() {
            tracing::info!("stopping: waiting for the {} message(s) being handled", tasks.len());
        }
        while let Some(finished) = tasks.join_next().await {
            log_task_failure(finished);
        }

        if let Err(error) = self.transport.close().await {
            tracing::error!(
                code = error.code(),
                "could not give back the messages received in advance; they will be delivered again after the \
                 transport's redeliver timeout: {error}"
            );
        }

        let counts = &router.counts;
        tracing::info!(
            handled = counts.handled.load(Ordering::Relaxed),
            retried = counts.retried.load(Ordering::Relaxed),
            rejected = counts.rejected.load(Ordering::Relaxed),
            "worker stopped"
        );

        result
    }
}

impl Router {
    async fn process<T: Transport>(&self, transport: &T, delivery: Delivery<T::Receipt>) {
        let Delivery { envelope, receipt } = delivery;
        let message_type = envelope
            .message_type()
            .map(normalize_type)
            .unwrap_or_default()
            .to_owned();
        let retries = envelope.retry_count();
        let attempt = retries + 1;
        let policy = self.retry.for_envelope(&envelope);
        let retry_deadline_passed = envelope
            .header(crate::retry::RETRY_UNTIL_HEADER)
            .and_then(|until| until.parse::<u64>().ok())
            .is_some_and(|until| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .is_ok_and(|now| now.as_secs() >= until)
            });
        let started = Instant::now();

        let outcome = match self.routes.get(&message_type).or(self.fallback.as_ref()) {
            // The handler runs in its own task so that a panic is caught and the message retried.
            Some(route) => match tokio::spawn(route(envelope.clone())).await {
                Ok(outcome) => outcome,
                Err(join_error) => Err(HandlerError::retry(format!(
                    "the handler panicked: {}",
                    panic_message(join_error)
                ))),
            },
            None if message_type.is_empty() => Err(HandlerError::reject(
                "the message has no `type` header, so no handler can be chosen. Set `serializer: \
                 messenger.transport.symfony_serializer` on this transport in messenger.yaml",
            )),
            None => Err(HandlerError::reject(format!(
                "no handler for `{message_type}`. Register one with .route(..), or stop routing this class to \
                 the Rust transport in messenger.yaml (handled here: {})",
                self.handled_types()
            ))),
        };
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let shown_type = if message_type.is_empty() {
            "(no type)"
        } else {
            &message_type
        };

        let (acknowledged, action) = match outcome {
            Ok(()) => {
                self.counts.handled.fetch_add(1, Ordering::Relaxed);
                tracing::debug!(message_type, attempt, elapsed_ms, "{shown_type} handled");
                (transport.ack(receipt).await, "acknowledge it")
            }
            Err(HandlerError::Retry(error)) if retries < policy.max_retries && !retry_deadline_passed => {
                self.counts.retried.fetch_add(1, Ordering::Relaxed);
                let delay = policy.delay_for(attempt);
                tracing::warn!(
                    message_type,
                    attempt,
                    max_attempts = policy.max_retries + 1,
                    retry_in_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                    elapsed_ms,
                    "{shown_type} failed (attempt {attempt} of {}), retrying in {delay:?}: {error}",
                    policy.max_retries + 1,
                );
                let scheduled = transport
                    .retry(receipt, envelope.with_retry_count(attempt), delay)
                    .await;
                (scheduled, "schedule its retry")
            }
            Err(HandlerError::Retry(error)) => {
                self.counts.rejected.fetch_add(1, Ordering::Relaxed);
                tracing::error!(
                    message_type,
                    attempt,
                    elapsed_ms,
                    body = %preview(envelope.body()),
                    "{shown_type} failed {attempt} time(s), giving up and rejecting it: {error}"
                );
                let reason = format!("{error} (failed {attempt} time(s), no retry left)");
                (transport.reject(receipt, &reason).await, "reject it")
            }
            Err(HandlerError::Reject(error)) => {
                self.counts.rejected.fetch_add(1, Ordering::Relaxed);
                tracing::error!(
                    message_type,
                    attempt,
                    elapsed_ms,
                    body = %preview(envelope.body()),
                    "{shown_type} rejected, it will not be retried: {error}"
                );
                (transport.reject(receipt, &error.to_string()).await, "reject it")
            }
        };

        if let Err(error) = acknowledged {
            tracing::error!(
                message_type,
                code = error.code(),
                "{shown_type}: could not {action}; the transport will deliver it again: {error}"
            );
        }
    }

    fn handled_types(&self) -> String {
        let mut types: Vec<&str> = self.routes.keys().map(String::as_str).collect();
        if types.is_empty() {
            return "none".into();
        }
        types.sort_unstable();
        types.join(", ")
    }
}

/// The start of a message body, for logs.
fn preview(body: &str) -> String {
    const MAX: usize = 200;
    match body.char_indices().nth(MAX) {
        Some((cut, _)) => format!("{}… ({} bytes)", &body[..cut], body.len()),
        None => body.to_owned(),
    }
}

fn panic_message(error: tokio::task::JoinError) -> String {
    if !error.is_panic() {
        return error.to_string();
    }
    let payload = error.into_panic();
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into())
}

fn log_task_failure(finished: Result<(), tokio::task::JoinError>) {
    if let Err(error) = finished {
        tracing::error!("a message task stopped unexpectedly: {}", panic_message(error));
    }
}

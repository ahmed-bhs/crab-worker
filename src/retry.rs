use std::time::Duration;

use crate::Envelope;

/// Retries a transport sets on one message, over the consumer's policy: Laravel's `$tries`.
pub const MAX_RETRIES_HEADER: &str = "X-Crab-Worker-Max-Retries";
/// Delays before each retry, in seconds, comma-separated; the last one repeats: Laravel's `$backoff`.
pub const BACKOFF_HEADER: &str = "X-Crab-Worker-Backoff";
/// No retry after this Unix time, in seconds: Laravel's `retryUntil()`.
pub const RETRY_UNTIL_HEADER: &str = "X-Crab-Worker-Retry-Until";
/// Longest time for this message, in seconds, 0 for no limit, over
/// [`Consumer::handler_timeout`](crate::Consumer::handler_timeout): Laravel's `$timeout`.
pub const TIMEOUT_HEADER: &str = "X-Crab-Worker-Timeout";
/// Set to `1`, a message that takes too long is rejected, not retried: Laravel's `$failOnTimeout`.
pub const FAIL_ON_TIMEOUT_HEADER: &str = "X-Crab-Worker-Fail-On-Timeout";

/// How failed messages are retried. The defaults are Symfony's.
///
/// A message is retried `max_retries` times, waiting `delay`, then `delay * multiplier`, and so
/// on, capped at `max_delay`. After that it is rejected.
#[derive(Debug, Clone, PartialEq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub delay: Duration,
    pub multiplier: f64,
    pub max_delay: Option<Duration>,
    /// Fixed delays, one per retry, the last one repeating (Laravel's `$backoff`). When not
    /// empty, they replace `delay` and `multiplier`.
    pub backoff: Vec<Duration>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            delay: Duration::from_secs(1),
            multiplier: 2.0,
            max_delay: None,
            backoff: Vec::new(),
        }
    }
}

impl RetryPolicy {
    /// Never retry: every failure rejects the message.
    #[must_use]
    pub fn none() -> Self {
        Self {
            max_retries: 0,
            ..Self::default()
        }
    }

    /// Delay before retry number `retry` (the first retry is 1).
    #[must_use]
    pub fn delay_for(&self, retry: u32) -> Duration {
        if let Some(last) = self.backoff.last() {
            let index = usize::try_from(retry.saturating_sub(1)).unwrap_or(usize::MAX);
            return *self.backoff.get(index).unwrap_or(last);
        }
        let exponent = i32::try_from(retry.saturating_sub(1)).unwrap_or(i32::MAX);
        let seconds = self.delay.as_secs_f64() * self.multiplier.max(1.0).powi(exponent);
        let delay = Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX);

        match self.max_delay {
            Some(max_delay) => delay.min(max_delay),
            None => delay,
        }
    }
}

/// Variables shared with Symfony's `retry_strategy`, in Symfony's units.
pub const MAX_RETRIES_ENV: &str = "CRAB_WORKER_MAX_RETRIES";
pub const RETRY_DELAY_ENV: &str = "CRAB_WORKER_RETRY_DELAY";
pub const RETRY_MULTIPLIER_ENV: &str = "CRAB_WORKER_RETRY_MULTIPLIER";
pub const RETRY_MAX_DELAY_ENV: &str = "CRAB_WORKER_RETRY_MAX_DELAY";

impl RetryPolicy {
    /// The policy of Symfony's `retry_strategy`, from the variables both sides read; Symfony's
    /// defaults for those not set:
    ///
    /// ```yaml
    /// # config/packages/messenger.yaml
    /// retry_strategy:
    ///     max_retries: '%env(int:CRAB_WORKER_MAX_RETRIES)%'          # 3
    ///     delay: '%env(int:CRAB_WORKER_RETRY_DELAY)%'                # 1000 (ms)
    ///     multiplier: '%env(float:CRAB_WORKER_RETRY_MULTIPLIER)%'    # 2
    ///     max_delay: '%env(int:CRAB_WORKER_RETRY_MAX_DELAY)%'        # 0 (ms): no limit
    /// ```
    ///
    /// # Errors
    ///
    /// [`crate::Error::Config`] if a variable is not a number.
    pub fn from_env() -> crate::Result<Self> {
        Self::from_vars(|name| std::env::var(name).ok())
    }

    /// Like [`from_env`](Self::from_env), with the variables from `env`.
    ///
    /// # Errors
    ///
    /// [`crate::Error::Config`] if a variable is not a number.
    pub fn from_vars(env: impl Fn(&str) -> Option<String>) -> crate::Result<Self> {
        fn number<T: std::str::FromStr>(env: &impl Fn(&str) -> Option<String>, name: &str) -> crate::Result<Option<T>> {
            env(name)
                .filter(|value| !value.is_empty())
                .map(|value| {
                    value
                        .trim()
                        .parse()
                        .map_err(|_| crate::Error::Config(format!("{name} is `{value}`, which is not a number")))
                })
                .transpose()
        }

        let mut policy = Self::default();
        if let Some(max_retries) = number(&env, MAX_RETRIES_ENV)? {
            policy.max_retries = max_retries;
        }
        if let Some(milliseconds) = number(&env, RETRY_DELAY_ENV)? {
            policy.delay = Duration::from_millis(milliseconds);
        }
        if let Some(multiplier) = number(&env, RETRY_MULTIPLIER_ENV)? {
            policy.multiplier = multiplier;
        }
        if let Some(milliseconds) = number::<u64>(&env, RETRY_MAX_DELAY_ENV)? {
            policy.max_delay = (milliseconds > 0).then(|| Duration::from_millis(milliseconds));
        }
        Ok(policy)
    }
}

impl RetryPolicy {
    /// This policy, with what the message's own headers change: [`MAX_RETRIES_HEADER`] and
    /// [`BACKOFF_HEADER`].
    #[must_use]
    pub fn for_envelope(&self, envelope: &Envelope) -> Self {
        let mut policy = self.clone();
        if let Some(max_retries) = envelope.header(MAX_RETRIES_HEADER).and_then(|value| value.parse().ok()) {
            policy.max_retries = max_retries;
        }
        if let Some(backoff) = envelope.header(BACKOFF_HEADER) {
            let delays: Option<Vec<Duration>> = backoff
                .split(',')
                .map(|seconds| seconds.trim().parse().ok().map(Duration::from_secs))
                .collect();
            if let Some(delays) = delays.filter(|delays| !delays.is_empty()) {
                policy.backoff = delays;
            }
        }
        policy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_like_symfony() {
        let policy = RetryPolicy::default();

        assert_eq!(policy.delay_for(1), Duration::from_secs(1));
        assert_eq!(policy.delay_for(2), Duration::from_secs(2));
        assert_eq!(policy.delay_for(3), Duration::from_secs(4));
    }

    #[test]
    fn delays_are_capped() {
        let policy = RetryPolicy {
            max_delay: Some(Duration::from_secs(3)),
            ..RetryPolicy::default()
        };

        assert_eq!(policy.delay_for(3), Duration::from_secs(3));
        assert_eq!(policy.delay_for(1_000), Duration::from_secs(3));
    }

    #[test]
    fn a_message_can_set_its_own_retries_like_laravel() {
        let mut envelope = Envelope::json("App\\Jobs\\SendInvoice", "{}");
        envelope.headers_mut().insert(MAX_RETRIES_HEADER.into(), "4".into());
        envelope.headers_mut().insert(BACKOFF_HEADER.into(), "1,5,10".into());

        let policy = RetryPolicy::default().for_envelope(&envelope);

        assert_eq!(policy.max_retries, 4);
        assert_eq!(policy.delay_for(1), Duration::from_secs(1));
        assert_eq!(policy.delay_for(3), Duration::from_secs(10));
        assert_eq!(policy.delay_for(4), Duration::from_secs(10));
    }

    #[test]
    fn reads_symfonys_retry_strategy_from_the_shared_variables() {
        let vars = [
            (MAX_RETRIES_ENV, "5"),
            (RETRY_DELAY_ENV, "500"),
            (RETRY_MULTIPLIER_ENV, "3"),
            (RETRY_MAX_DELAY_ENV, "0"),
        ];
        let env = |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned());

        let policy = RetryPolicy::from_vars(env).unwrap();

        assert_eq!(policy.max_retries, 5);
        assert_eq!(policy.delay_for(2), Duration::from_millis(1500));
        assert_eq!(policy.max_delay, None);
        assert_eq!(RetryPolicy::from_vars(|_| None).unwrap(), RetryPolicy::default());
        assert!(RetryPolicy::from_vars(|_| Some("three".into())).is_err());
    }
}

use std::time::Duration;

use crate::Envelope;

/// Retries a transport sets on one message, over the consumer's policy: Laravel's `$tries`.
pub const MAX_RETRIES_HEADER: &str = "X-Crab-Worker-Max-Retries";
/// Delays before each retry, in seconds, comma-separated; the last one repeats: Laravel's `$backoff`.
pub const BACKOFF_HEADER: &str = "X-Crab-Worker-Backoff";
/// No retry after this Unix time, in seconds: Laravel's `retryUntil()`.
pub const RETRY_UNTIL_HEADER: &str = "X-Crab-Worker-Retry-Until";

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
}

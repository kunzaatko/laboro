//! Retrying HTTP requests: capped exponential backoff with full jitter, or the server's
//! `Retry-After` when it asks for longer. The Zotero client and the model endpoints (embedding,
//! rerank, enrichment) share the policy type and the delays.

use std::future::Future;
use std::num::NonZeroU32;
use std::time::Duration;

/// Retry/backoff policy for one client.
///
/// Capped exponential backoff with full jitter: each retry delay is sampled
/// uniformly from `[0, min(cap, base * multiplier^(attempt-1))]`.
#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Total number of attempts (including the first), at least 1.
    pub total_attempts: NonZeroU32,
    /// Base delay for the first retry.
    pub base_delay: Duration,
    /// Multiplied by the attempt count for exponential backoff.
    pub multiplier: u32,
    /// Upper bound on any single backoff delay.
    pub cap: Duration,
}

impl RetryPolicy {
    /// The full-jitter delay after failed attempt `attempt` (1-based): uniform in
    /// `[0, min(cap, base * multiplier^(attempt-1))]`.
    pub(crate) fn delay(&self, attempt: u32) -> Duration {
        let exponent = attempt.saturating_sub(1);
        let scaled = self.base_delay.as_millis().saturating_mul(u128::from(self.multiplier.saturating_pow(exponent)));
        let upper_ms = scaled.min(self.cap.as_millis()).max(1);
        // Full jitter needs no statistical quality; a random UUID is an existing entropy source.
        let ms = uuid::Uuid::new_v4().as_u128() % (upper_ms + 1);
        Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX))
    }
}

/// Requests to model endpoints: six attempts, the retries after up to 1, 2, 4, 8 and 16 s, so a
/// burst of parallel requests spreads out over about half a minute before one gives up.
pub(crate) const MODEL_RETRY: RetryPolicy = RetryPolicy {
    total_attempts: NonZeroU32::MIN.saturating_add(5),
    base_delay: Duration::from_secs(1),
    multiplier: 2,
    cap: Duration::from_secs(16),
};

/// The longest `Retry-After` a model request waits out; a longer one fails the request at once.
pub(crate) const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// A response's `Retry-After` in seconds.
pub(crate) fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

/// What a failed attempt allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The failure is final.
    Final,
    /// Sending again may succeed (a transport error, 429 or 5xx), after at least the server's
    /// `Retry-After` when it sent one.
    Retry(Option<Duration>),
}

/// Sends until it succeeds, fails finally, or the policy's attempts run out: a retryable failure
/// waits the jittered backoff, or the `Retry-After` when longer. A `Retry-After` over
/// [`MAX_RETRY_AFTER`] fails at once. The error is the last attempt's.
pub(crate) async fn retrying<T, E, F, Fut>(
    policy: &RetryPolicy,
    mut send: F,
    verdict: impl Fn(&E) -> Verdict,
) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let mut attempt = 1;
    loop {
        let error = match send().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let Verdict::Retry(after) = verdict(&error) else {
            return Err(error);
        };
        if attempt >= policy.total_attempts.get() || after.is_some_and(|after| after > MAX_RETRY_AFTER) {
            return Err(error);
        }
        tokio::time::sleep(policy.delay(attempt).max(after.unwrap_or_default())).await;
        attempt += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    const FAST: RetryPolicy = RetryPolicy {
        base_delay: Duration::from_millis(1),
        cap: Duration::from_millis(1),
        ..MODEL_RETRY
    };

    #[test]
    fn delays_grow_exponentially_up_to_the_cap() {
        for attempt in 1..=8 {
            let upper = Duration::from_secs(1 << (attempt - 1).min(4));
            assert!(MODEL_RETRY.delay(attempt) <= upper, "attempt {attempt}");
        }
    }

    #[tokio::test]
    async fn retries_until_success_or_the_last_attempt_and_stops_at_a_final_error() {
        let sent = AtomicU32::new(0);
        let third = retrying(
            &FAST,
            || async {
                let attempt = sent.fetch_add(1, Ordering::Relaxed) + 1;
                if attempt < 3 {
                    Err(attempt)
                } else {
                    Ok(attempt)
                }
            },
            |_| Verdict::Retry(None),
        )
        .await;
        assert_eq!(third, Ok(3));

        sent.store(0, Ordering::Relaxed);
        let exhausted: Result<(), u32> =
            retrying(&FAST, || async { Err(sent.fetch_add(1, Ordering::Relaxed) + 1) }, |_| Verdict::Retry(None)).await;
        assert_eq!(exhausted, Err(FAST.total_attempts.get()), "the last attempt's error");

        sent.store(0, Ordering::Relaxed);
        let first: Result<(), u32> =
            retrying(&FAST, || async { Err(sent.fetch_add(1, Ordering::Relaxed) + 1) }, |_| Verdict::Final).await;
        assert_eq!(first, Err(1));

        sent.store(0, Ordering::Relaxed);
        let too_long = Verdict::Retry(Some(MAX_RETRY_AFTER + Duration::from_secs(1)));
        let asked: Result<(), u32> =
            retrying(&FAST, || async { Err(sent.fetch_add(1, Ordering::Relaxed) + 1) }, |_| too_long).await;
        assert_eq!(asked, Err(1), "a Retry-After over the limit is not waited out");
    }
}

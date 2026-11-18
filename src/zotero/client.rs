//! Shared configurable Zotero API client execution gateway.
//!
//! This module owns the one configurable `Client` wrapper around the
//! progenitor-generated Zotero SDK. It is the single owner of request
//! execution, rate-limit enforcement, and retry/backoff behavior for both the
//! local and remote transports (see the `zotero-library-driver` OpenSpec
//! spec, requirement "Zotero clients SHALL encode usable state in their
//! types").
//!
//! Every outbound Zotero API request — including health checks, reads, writes,
//! and attachment workflows — executes through [`Client::execute`]. Services
//! submit a *factory* that rebuilds a generated-SDK request on every attempt;
//! they never call a generated builder's `.send()` outside this gateway. This
//! centralizes transport policy (rate limiting, retry, backoff, jitter, and
//! Zotero `Backoff`/`Retry-After` pause gates) without duplicating it across
//! services.
//!
//! The gateway's retry and rate-limit behavior stays within one selected
//! client/backend; it never selects another backend or switches between local
//! and remote.

use std::future::Future;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use governor::{Quota, RateLimiter};
use rand::RngExt;
use tokio::sync::Mutex;

use crate::zotero::generated::zotero_web;

/// The transport that a [`Client`] targets. Drives a few policy distinctions
/// (e.g. Zotero `Backoff` pause handling is remote-only) and source tagging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Local Zotero API (reads only).
    Local,
    /// Web API (reads fallback + writes).
    Remote,
}

/// HTTP method of a request, used by the gateway for policy decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "Head and Put is never constructed")]
pub(crate) enum RequestMethod {
    Get,
    Head,
    Put,
    Patch,
    Post,
    Delete,
}

/// Classification of a request for the execution gateway.
///
/// Its fields are private and can only be set through the safe constructors, so
/// an unsafe combination (e.g. a retryable `POST` or an unprotected mutation
/// marked retryable) cannot be constructed by a caller. Retryability is derived
/// from the HTTP method plus whether a Zotero version precondition is present,
/// in line with the OpenSpec retry policy.
#[derive(Debug, Clone, Copy)]
pub struct RequestClass {
    method: RequestMethod,
    /// Whether the request is "dialog-bearing" for local rate limiting.
    dialog: bool,
    /// Whether the request may be retried after a transient failure.
    retryable: bool,
}

impl RequestClass {
    /// A retryable `GET` (reads and health checks).
    pub fn get() -> Self {
        Self::new(RequestMethod::Get, false, true)
    }

    /// A retryable `HEAD`.
    ///
    /// Not yet used by current services; part of the full classification API.
    #[allow(dead_code)]
    pub fn head() -> Self {
        Self::new(RequestMethod::Head, false, true)
    }

    /// A `POST`. Never retried: item creates and attachment uploads are not
    /// safe to resend without an explicit Zotero idempotency contract.
    pub fn post() -> Self {
        Self::new(RequestMethod::Post, false, false)
    }

    /// A `PUT`, retryable only when a Zotero version precondition is present.
    ///
    /// Not yet used by current services; part of the full classification API.
    #[allow(dead_code)]
    pub fn put(version_preconditioned: bool) -> Self {
        Self::new(RequestMethod::Put, false, version_preconditioned)
    }

    /// A `PATCH`, retryable only when a Zotero version precondition is present.
    pub fn patch(version_preconditioned: bool) -> Self {
        Self::new(RequestMethod::Patch, false, version_preconditioned)
    }

    /// A `DELETE`, retryable only when a Zotero version precondition is
    /// present.
    pub fn delete(version_preconditioned: bool) -> Self {
        Self::new(RequestMethod::Delete, false, version_preconditioned)
    }

    /// Marks this request as dialog-bearing (local rate limiting).
    ///
    /// Not yet used by current services (no current request is classified
    /// dialog-bearing); part of the full classification API.
    #[allow(dead_code)]
    pub fn with_dialog(mut self) -> Self {
        self.dialog = true;
        self
    }

    /// Returns whether this request is `POST` (never retried, even as a
    /// defensive guard in the gateway).
    pub fn is_post(&self) -> bool {
        self.method == RequestMethod::Post
    }

    fn new(method: RequestMethod, dialog: bool, retryable: bool) -> Self {
        Self {
            method,
            dialog,
            retryable,
        }
    }
}

/// Retry/backoff policy for one client instance.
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

/// Initialization-time transport-policy configuration for a [`Client`].
///
/// Local and remote clients receive different defaults (see
/// [`local_policy`] and [`remote_policy`]). Policies stay independently
/// configurable pending a dedicated application configuration system.
#[derive(Debug, Clone, Copy)]
pub struct ClientPolicy {
    pub retry: RetryPolicy,
    /// Maximum number of concurrent in-flight requests (`None` = no gate).
    pub concurrency: Option<usize>,
    /// General per-client rate limit (`Some` => enforced for every request).
    pub general_quota: Option<Quota>,
    /// Dialog-bearing request rate limit (`Some` => enforced for dialog
    /// requests only).
    pub dialog_quota: Option<Quota>,
}

/// Default local policy: no general throughput quota, a five-per-minute
/// dialog-request quota, two total attempts, 100ms base, x2 multiplier,
/// 500ms cap, full jitter.
pub fn local_policy() -> ClientPolicy {
    ClientPolicy {
        retry: RetryPolicy {
            total_attempts: TWO_ATTEMPTS,
            base_delay: Duration::from_millis(100),
            multiplier: 2,
            cap: Duration::from_millis(500),
        },
        concurrency: None,
        general_quota: None,
        dialog_quota: Some(Quota::per_minute(FIVE_PER_MINUTE)),
    }
}

/// Default remote policy: a four-request concurrency gate, five total
/// attempts, 250ms base, x2 multiplier, 2s cap, full jitter, and a
/// ten-requests-per-second general `governor` quota (burst capacity 10) so
/// the client paces and never bursts past Zotero's undocumented per-key limit.
pub fn remote_policy() -> ClientPolicy {
    ClientPolicy {
        retry: RetryPolicy {
            total_attempts: FIVE_ATTEMPTS,
            base_delay: Duration::from_millis(250),
            multiplier: 2,
            cap: Duration::from_secs(2),
        },
        concurrency: Some(4),
        general_quota: Some(TEN_PER_SECOND_QUOTA),
        dialog_quota: None,
    }
}

/// Two total attempts (local retry policy).
const TWO_ATTEMPTS: NonZeroU32 = nonzero_literal(2);

/// Five total attempts (remote retry policy).
const FIVE_ATTEMPTS: NonZeroU32 = nonzero_literal(5);

/// Five dialog-bearing requests per minute (local dialog quota).
const FIVE_PER_MINUTE: NonZeroU32 = nonzero_literal(5);

/// Ten requests per second (remote general-quota rate), with a burst capacity
/// of ten.
const TEN_PER_SECOND: NonZeroU32 = nonzero_literal(10);

/// Sustain-and-burst web-API quotas for the remote transport.
///
/// Zotero does not publish a fixed per-window quota, but its official guidance is to keep
/// concurrency low and "reduce overall request rate" to avoid 429 responses (which can
/// escalate to a temporary key block). A ten-requests-per-second quota with a burst capacity
/// of ten (see [`remote_policy`]) paces the remote client while still allowing fixture-heavy
/// write runs to make progress. This is materially faster than the prior strict
/// one-request-per-second/burst-1 default, but it does NOT eliminate the underlying 429 risk:
/// Zotero's undocumented per-key limit can still be tripped by a concurrent test storm (a
/// 60-burst `per_minute` quota was observed to trigger a persistent key-wide 429 block). Keep
/// write integration tests single-threaded (`just test-integration-write` forces `-j 4`) so
/// all requests serialize through the one shared limiter. Tunable default pending the
/// dedicated application configuration system.
const TEN_PER_SECOND_QUOTA: Quota = Quota::per_second(TEN_PER_SECOND).allow_burst(TEN_PER_SECOND);

/// Const-constructs a [`NonZeroU32`] from a known non-zero literal.
///
/// `NonZeroU32::new` only returns `None` for zero, which is not a valid input
/// here; the `MIN` fallback is unreachable-in-practice and satisfies the
/// no-`unwrap`/`expect` rule while keeping the policy values explicit.
const fn nonzero_literal(value: u32) -> NonZeroU32 {
    match NonZeroU32::new(value) {
        Some(v) => v,
        None => NonZeroU32::MIN,
    }
}

/// The per-transport policy configuration for local and remote clients.
///
/// Local and remote clients receive different defaults by default (see
/// [`Default`]); this struct exists so a future application configuration
/// system can inject per-client overrides cleanly, rather than editing the
/// hard-coded defaults in construction calls.
#[derive(Debug, Clone, Copy)]
pub struct ClientPolicies {
    /// Policy for the local transport.
    pub local: ClientPolicy,
    /// Policy for the remote transport.
    pub remote: ClientPolicy,
}

impl Default for ClientPolicies {
    fn default() -> Self {
        Self {
            local: local_policy(),
            remote: remote_policy(),
        }
    }
}

/// A `ClientPolicies` with no retry backoff, no concurrency gate, no general
/// quota, and no dialog quota for BOTH transports.
///
/// Mock-server unit tests use this so they exercise request construction,
/// response parsing, error mapping, and version surfacing without the
/// production local/remote throttling and backoff defaults, which would only
/// slow the tests down and are never the behavior under test. Tests that
/// specifically assert throttling/retry semantics build their own policies
/// (e.g. [`crate::zotero::service`]'s `fast_remote_policy_for_tests`).
#[cfg(test)]
pub(crate) fn no_throttle_no_backoff_policies() -> ClientPolicies {
    let policy = ClientPolicy {
        // A single attempt means the retry/backoff path is never taken.
        retry: RetryPolicy {
            total_attempts: NonZeroU32::new(1).expect("1 is non-zero"),
            base_delay: Duration::ZERO,
            multiplier: 2,
            cap: Duration::ZERO,
        },
        concurrency: None,
        general_quota: None,
        dialog_quota: None,
    };
    ClientPolicies {
        local: policy,
        remote: policy,
    }
}

/// A direct (unkeyed) `governor` rate limiter with the in-memory state and
/// default clock.
type DirectRateLimiter =
    RateLimiter<governor::state::direct::NotKeyed, governor::state::InMemoryState, governor::clock::DefaultClock>;

/// Internal mutable state shared across all attempts and clones of a
/// [`Client`].
struct SharedState {
    /// Progenitor-generated SDK client targeting this instance's base URL.
    sdk: zotero_web::Client,
    /// Per-client concurrency gate (remote: four concurrent requests).
    semaphore: Option<Arc<tokio::sync::Semaphore>>,
    /// General per-client `governor` rate limiter (enforced for every request).
    general_limiter: Option<DirectRateLimiter>,
    /// Dialog-bearing request `governor` rate limiter (local: five per minute).
    dialog_limiter: Option<DirectRateLimiter>,
    /// Pause gate: next instant at which this client may send a request.
    /// Updated from Zotero `Backoff` and HTTP `Retry-After` headers.
    pause_until: Mutex<Option<Instant>>,
}

/// A configurable wrapper around the generated Zotero SDK, owning request
/// execution, retry behavior, and rate-limit enforcement for one transport.
#[derive(Clone)]
pub struct Client {
    state: Arc<SharedState>,
    /// The transport source (local or remote) of this client.
    pub(crate) source: Source,
    retry: RetryPolicy,
}

impl Client {
    /// Constructs a client for the given source with the given policy.
    ///
    /// The generated SDK client is built against `base_url` with no API key
    /// (the key is passed per-operation to the generated builders). Every
    /// instance gets its own `governor` limiter(s) and concurrency gate from
    /// `policy`.
    pub fn new(source: Source, base_url: &str, policy: &ClientPolicy) -> Self {
        let semaphore = policy.concurrency.map(|n| Arc::new(tokio::sync::Semaphore::new(n)));
        let general_limiter = policy.general_quota.map(RateLimiter::direct);
        let dialog_limiter = policy.dialog_quota.map(RateLimiter::direct);
        Self {
            state: Arc::new(SharedState {
                sdk: zotero_web::Client::new(base_url),
                semaphore,
                general_limiter,
                dialog_limiter,
                pause_until: Mutex::new(None),
            }),
            source,
            retry: policy.retry,
        }
    }

    /// Returns the generated SDK client for building requests inside a factory
    /// closure passed to [`execute`](Self::execute).
    pub fn sdk(&self) -> &zotero_web::Client {
        &self.state.sdk
    }

    /// Executes a generated-SDK request through the gateway.
    ///
    /// `factory` rebuilds the generated request on every attempt (including
    /// each retry), returning a future that performs the send. The gateway owns
    /// rate-limit waits, retries, backoff/jitter, and `Backoff`/`Retry-After`
    /// pause-gate updates.
    ///
    /// The gateway never changes the backend: retries and rate-limit waits
    /// remain within this selected client.
    #[allow(clippy::result_large_err)]
    pub async fn execute<T, Fut, F>(
        &self,
        class: RequestClass,
        factory: F,
    ) -> Result<zotero_web::ResponseValue<T>, zotero_web::Error<()>>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<zotero_web::ResponseValue<T>, zotero_web::Error<()>>>,
    {
        let total = self.retry.total_attempts.get() as usize;
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            self.await_pause_if_needed().await;
            let _permit = self.acquire_permit().await;
            self.await_rate_limit(class).await;

            match factory().await {
                Ok(rv) => {
                    // On success the remote client still honours a `Backoff` header
                    // (it may arrive on a successful response).
                    if self.source == Source::Remote
                        && let Some(dur) = backoff_header(rv.headers())
                    {
                        self.set_pause(dur).await;
                    }
                    return Ok(rv);
                }
                Err(err) => {
                    // Apply server-directed pauses regardless of whether the
                    // request will be retried: a valid `Retry-After` on a `429`
                    // and a `Backoff` header must block the client even when the
                    // request is non-retryable (e.g. POST) or out of attempts.
                    if self.source == Source::Remote || retry_after_from(&err).is_some() {
                        if let Some(dur) = retry_after_from(&err) {
                            self.set_pause(dur).await;
                        } else if let Some(dur) = backoff_from_err(&err) {
                            self.set_pause(dur).await;
                        }
                    }
                    // FIX: Should instead be unpresentable instead of defence in depth <17-08-2026>
                    // Defence-in-depth: never retry a `POST` even if a caller
                    // mis-constructs a class; retryability is derived from the
                    // method plus version-precondition flag.
                    if attempt < total && class.retryable && !class.is_post() && is_transient(&err) {
                        let delay = self.backoff_delay(attempt);
                        tokio::time::sleep(delay).await;
                        // Loop again for the next attempt.
                    } else {
                        return Err(err);
                    }
                }
            }
        }
    }

    /// Executes a raw `reqwest` request through the gateway.
    ///
    /// This is the escape hatch for the few Zotero reads whose response
    /// shapes the generated SDK cannot type — currently the `format=versions`
    /// maps and the local `file://` redirect probe — and it MUST NOT be used
    /// for any request a generated builder can express. Transport policy
    /// (pause gate, concurrency permit, rate limit, retry/backoff for
    /// retryable classes) is identical to [`execute`](Self::execute).
    ///
    /// The factory rebuilds the raw request on every attempt and returns the
    /// complete `reqwest::Response`; the caller owns status/header/body
    /// inspection.
    pub(crate) async fn execute_raw<F, Fut>(
        &self,
        class: RequestClass,
        factory: F,
    ) -> Result<reqwest::Response, reqwest::Error>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<reqwest::Response, reqwest::Error>>,
    {
        let total = self.retry.total_attempts.get() as usize;
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            self.await_pause_if_needed().await;
            let _permit = self.acquire_permit().await;
            self.await_rate_limit(class).await;

            match factory().await {
                Ok(response) => {
                    let status = response.status();
                    // A Zotero `Backoff` header must pause the remote client
                    // regardless of the response status.
                    if self.source == Source::Remote
                        && let Some(dur) = backoff_header(response.headers())
                    {
                        self.set_pause(dur).await;
                    }
                    // Successes and non-retryable responses return to the
                    // caller for status/outcome classification; retryable
                    // non-success statuses (408/429/5xx) are retried here,
                    // honoring a `Retry-After` pause first.
                    if status.is_success() || !class.retryable || attempt >= total || !status_is_retryable(status) {
                        // A retryable status that reached its final attempt
                        // still hands the caller the response, but a stated
                        // `Retry-After` must pause the client's next request
                        // exactly as an inter-attempt retry would.
                        if status_is_retryable(status)
                            && let Some(dur) = retry_after_header(response.headers())
                        {
                            self.set_pause(dur).await;
                        }
                        return Ok(response);
                    }
                    if let Some(dur) = retry_after_header(response.headers()) {
                        self.set_pause(dur).await;
                    }
                    let delay = self.backoff_delay(attempt);
                    tokio::time::sleep(delay).await;
                }
                Err(err) => {
                    // Transport failures carry no response headers, so only
                    // the policy backoff applies.
                    if attempt < total && class.retryable && raw_is_transport_transient(&err) {
                        let delay = self.backoff_delay(attempt);
                        tokio::time::sleep(delay).await;
                    } else {
                        return Err(err);
                    }
                }
            }
        }
    }

    /// Performs an out-of-band file-upload `POST` to a dynamic (non-Zotero)
    /// URL through the gateway's rate-limit and pause-gate controls.
    ///
    /// This is used for the Zotero attachment upload flow, which POSTs the
    /// file payload to a temporary URL returned by the authorize-upload step
    /// (an external object-storage URL, not a Zotero REST endpoint). It still
    /// honors the client's rate limiter, concurrency gate, and server-directed
    /// pause gates, but performs a single non-retrying `POST` (uploads are not
    /// safe to resend without an idempotency contract).
    ///
    /// Because the target is not a Zotero REST endpoint, Zotero `Backoff` and
    /// `Retry-After` response headers are intentionally NOT processed here
    /// (the Zotero rate-limit contract does not apply to the object-storage
    /// upload hop); only the client's own rate limit / pause gate is honored.
    ///
    /// Returns the raw `reqwest` response so the caller can inspect the status.
    pub async fn execute_upload(
        &self,
        url: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<reqwest::Response, reqwest::Error> {
        self.await_pause_if_needed().await;
        let _permit = self.acquire_permit().await;
        self.await_rate_limit(RequestClass::post()).await;
        self.state.sdk.client.post(url).header(reqwest::header::CONTENT_TYPE, content_type).body(body).send().await
    }

    /// Blocks until any active pause gate has expired.
    ///
    /// Loops so that if the pause gate is extended (a new `Backoff`/`Retry-After`
    /// arrives) while this request is already waiting, the request keeps waiting
    /// for the full server-directed duration. The gate is only cleared once it
    /// has fully elapsed; concurrent waiters all observe the same held gate.
    async fn await_pause_if_needed(&self) {
        loop {
            let now = Instant::now();
            let wait = {
                let mut guard = self.state.pause_until.lock().await;
                match *guard {
                    Some(p) if p > now => Some(p - now),
                    _ => {
                        // No outstanding (or already-expired) pause: clear a
                        // stale entry and stop.
                        *guard = None;
                        None
                    }
                }
            };
            match wait {
                Some(dur) => tokio::time::sleep(dur).await,
                None => return,
            }
        }
    }

    /// Acquires a concurrency permit if this client has a concurrency gate.
    ///
    /// A closed semaphore (which cannot normally occur — it is only closed by
    /// being dropped) simply yields no permit so the request still proceeds.
    async fn acquire_permit(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let sem = self.state.semaphore.as_ref()?;
        sem.clone().acquire_owned().await.ok()
    }

    /// Awaits this client's applicable per-client rate limiter(s).
    async fn await_rate_limit(&self, class: RequestClass) {
        if let Some(general) = &self.state.general_limiter {
            general.until_ready().await;
        }
        if class.dialog
            && let Some(dialog) = &self.state.dialog_limiter
        {
            dialog.until_ready().await;
        }
    }

    /// Sets the pause gate to `now + duration`, preventing new requests for the
    /// given duration.
    async fn set_pause(&self, duration: Duration) {
        let mut guard = self.state.pause_until.lock().await;
        let target = Instant::now() + duration;
        // Keep the longest outstanding pause so rapid backoff responses do not
        // shrink an already-active pause.
        match guard.as_ref() {
            Some(existing) if *existing >= target => {}
            _ => *guard = Some(target),
        }
    }

    /// Computes a full-jitter backoff delay for the given attempt index.
    ///
    /// The upper bound is `min(cap, base * multiplier^(attempt-1))`; the delay
    /// is sampled uniformly in `[0, upper]`.
    fn backoff_delay(&self, attempt: usize) -> Duration {
        let exponent = (attempt - 1) as u32;
        let scaled =
            self.retry.base_delay.as_millis().saturating_mul(self.retry.multiplier.saturating_pow(exponent) as u128);
        let cap_ms = self.retry.cap.as_millis();
        let upper_ms = scaled.min(cap_ms).max(1);
        let ms = rand::rng().random_range(0..=upper_ms);
        Duration::from_millis(ms as u64)
    }
}

/// Whether a raw transport failure is transient (connect/timeout). HTTP
/// error statuses are not transport failures — `reqwest` returns them as
/// successful `Response`s for status inspection.
fn raw_is_transport_transient(err: &reqwest::Error) -> bool {
    err.is_connect() || err.is_timeout()
}

/// Whether an HTTP status is retryable under the Zotero read policy:
/// `408`, `429`, or any `5xx`.
fn status_is_retryable(status: reqwest::StatusCode) -> bool {
    let code = status.as_u16();
    code == 408 || code == 429 || (500..600).contains(&code)
}

/// Extracts a valid `Retry-After` header value from a response header map.
fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

/// Whether a progenitor error is transient: a transport-level failure or a
/// retryable HTTP status.
fn is_transient<T>(err: &zotero_web::Error<T>) -> bool {
    match err {
        // Genuine transport-level failures (connection reset, timeout, etc.)
        // are always transient regardless of any associated status.
        zotero_web::Error::CommunicationError(_) | zotero_web::Error::InvalidUpgrade(_) => true,
        // `ResponseBodyError` is a response-parsing failure, not a transport
        // failure; it is only retried when its status is a retryable HTTP
        // status (in practice 2xx, so not retried — resending could duplicate
        // an already-applied mutation).
        _ => err.status().is_some_and(status_is_retryable),
    }
}

/// Extracts a Zotero `Backoff` header value from a response header map.
fn backoff_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get("Backoff")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
}

/// Extracts a `Backoff` header from a progenitor error's response, if any.
fn backoff_from_err<T>(err: &zotero_web::Error<T>) -> Option<Duration> {
    match err {
        zotero_web::Error::ErrorResponse(full) => backoff_header(full.headers()),
        _ => None,
    }
}

/// Extracts a valid `Retry-After` header from a progenitor error's response.
///
/// Returns `None` when the header is absent or unparseable.
fn retry_after_from<T>(err: &zotero_web::Error<T>) -> Option<Duration> {
    match err {
        zotero_web::Error::ErrorResponse(full) => retry_after_header(full.headers()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU32, NonZeroU64};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use tokio::time::Instant;

    use crate::integrations::LAST_MODIFIED_VERSION_HEADER;
    use crate::zotero::generated::zotero_web::types;

    use super::{Client, ClientPolicy, RequestClass, RetryPolicy, Source, local_policy, remote_policy};

    mod generated {
        #![expect(dead_code, clippy::all, reason = "Progenitor-generated httpmock helpers")]
        include!(concat!(env!("OUT_DIR"), "/httpmock.rs"));
    }
    use generated::MockServerExt;

    const SERVER_DIRECTED_PAUSE: Duration = Duration::from_secs(1);
    // CI schedulers can resume tasks slightly after/around wall-clock boundaries.
    const SCHEDULER_TOLERANCE: Duration = Duration::from_millis(100);

    fn test_remote_policy(total_attempts: u32) -> ClientPolicy {
        let mut policy = remote_policy();
        policy.retry = RetryPolicy {
            total_attempts: NonZeroU32::new(total_attempts.max(1)).expect("at least 1 is non-zero"),
            base_delay: Duration::from_millis(20),
            multiplier: 2,
            cap: Duration::from_millis(80),
        };
        // Tests that validate retry/backoff timing should isolate those gates from
        // the default 1 req/s quota pacing.
        policy.general_quota = None;
        policy
    }

    fn fast_remote_policy() -> ClientPolicy {
        test_remote_policy(3)
    }

    fn one_attempt_policy() -> ClientPolicy {
        test_remote_policy(1)
    }

    fn item_data(item_type: &str, title: &str) -> types::ItemData {
        types::ItemData {
            item_type: item_type.into(),
            title: Some(title.into()),
            ..Default::default()
        }
    }

    fn item(key: &str, version: i64, item_type: &str, title: &str) -> types::Item {
        crate::zotero::test_fixtures::item(key, version, item_type, title)
    }

    #[test]
    fn local_and_remote_policy_defaults_match_spec() {
        let local = local_policy();
        assert_eq!(local.retry.total_attempts.get(), 2);
        assert_eq!(local.retry.base_delay, Duration::from_millis(100));
        assert_eq!(local.retry.multiplier, 2);
        assert_eq!(local.retry.cap, Duration::from_millis(500));
        assert_eq!(local.concurrency, None);
        assert!(local.general_quota.is_none());
        assert!(local.dialog_quota.is_some());

        let remote = remote_policy();
        assert_eq!(remote.retry.total_attempts.get(), 5);
        assert_eq!(remote.retry.base_delay, Duration::from_millis(250));
        assert_eq!(remote.retry.multiplier, 2);
        assert_eq!(remote.retry.cap, Duration::from_secs(2));
        assert_eq!(remote.concurrency, Some(4));
        // Remote general quota: ten-requests-per-second pacing with burst capacity `10`.
        let quota = remote.general_quota.expect("remote default carries a general governor quota");
        assert_eq!(
            quota.replenish_interval(),
            Duration::from_millis(100),
            "remote general quota replenishes ten times per second (10 req/s)"
        );
        assert_eq!(quota.burst_size().get(), 10, "remote general quota has burst capacity 10");
        assert!(remote.dialog_quota.is_none());
    }

    #[tokio::test]
    async fn shared_single_client_bounds_concurrency_for_many_callers() {
        let server = httpmock::MockServer::start();
        let limit = NonZeroU64::new(1).expect("1 is non-zero");
        server.list_top_items(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .limit(limit)
                .format(types::OutputFormat::Versions)
                .zotero_api_version(3);
            let empty: Vec<types::Item> = Vec::new();
            then.ok(&empty).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "1").delay(Duration::from_millis(60));
        });

        // Use the fast test policy (4-concurrency gate, no general throughput
        // quota) so this test isolates the CONCURRENCY bound without paying the
        // general quota's per-second pace.
        let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..12 {
            let client = client.clone();
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            handles.push(tokio::spawn(async move {
                let sdk = client.sdk().clone();
                client
                    .execute(RequestClass::get(), move || {
                        let sdk = sdk.clone();
                        let active = Arc::clone(&active);
                        let peak = Arc::clone(&peak);
                        async move {
                            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                            peak.fetch_max(current, Ordering::SeqCst);
                            let result = sdk
                                .list_top_items()
                                .library_type(types::LibraryType::Users)
                                .library_id(0)
                                .limit(limit)
                                .format(types::OutputFormat::Versions)
                                .zotero_api_version(3)
                                .send()
                                .await;
                            active.fetch_sub(1, Ordering::SeqCst);
                            result
                        }
                    })
                    .await
            }));
        }

        for handle in handles {
            let response = handle.await.expect("task should join");
            response.expect("request should succeed");
        }

        assert!(peak.load(Ordering::SeqCst) <= 4, "peak in-flight requests must honor remote concurrency gate");
    }

    #[tokio::test]
    async fn retries_get_on_transient_5xx() {
        let server = httpmock::MockServer::start();

        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"ABCD2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        let ok_item = item("EFGH6789", 7, "book", "Recovered");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"EFGH6789".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&ok_item).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "7");
        });

        let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
        let attempts = Arc::new(AtomicUsize::new(0));
        let sdk = client.sdk().clone();
        let response = client
            .execute(RequestClass::get(), {
                let attempts = Arc::clone(&attempts);
                move || {
                    let sdk = sdk.clone();
                    let attempts = Arc::clone(&attempts);
                    async move {
                        let call = attempts.fetch_add(1, Ordering::SeqCst);
                        let key = if call == 0 {
                            "ABCD2345"
                        } else {
                            "EFGH6789"
                        };
                        sdk.get_item()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .item_key(key)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                }
            })
            .await
            .expect("second attempt should succeed");

        assert_eq!(response.into_inner().key, "EFGH6789");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn retries_get_on_408_and_429_retry_after() {
        let server_408 = httpmock::MockServer::start();
        server_408.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"JKLM2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.into_inner().status(408);
        });
        let ok_after_408 = item("NPQR6789", 8, "book", "After 408");
        server_408.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"NPQR6789".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&ok_after_408).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "8");
        });

        let client_408 = Client::new(Source::Remote, &server_408.base_url(), &fast_remote_policy());
        let attempts_408 = Arc::new(AtomicUsize::new(0));
        let sdk_408 = client_408.sdk().clone();
        client_408
            .execute(RequestClass::get(), {
                let attempts_408 = Arc::clone(&attempts_408);
                move || {
                    let sdk_408 = sdk_408.clone();
                    let attempts_408 = Arc::clone(&attempts_408);
                    async move {
                        let call = attempts_408.fetch_add(1, Ordering::SeqCst);
                        let key = if call == 0 {
                            "JKLM2345"
                        } else {
                            "NPQR6789"
                        };
                        sdk_408
                            .get_item()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .item_key(key)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                }
            })
            .await
            .expect("408 should retry once");
        assert_eq!(attempts_408.load(Ordering::SeqCst), 2);

        let server_429 = httpmock::MockServer::start();
        server_429.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("first429").zotero_api_version(3);
            then.into_inner().status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
        });
        let ok_after_429 = vec![item("WXYZ6789", 9, "book", "After 429")];
        server_429.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("after429").zotero_api_version(3);
            then.ok(&ok_after_429.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "9");
        });

        let client_429 = Client::new(Source::Remote, &server_429.base_url(), &fast_remote_policy());
        let attempt_starts = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let attempts_429 = Arc::new(AtomicUsize::new(0));
        let sdk_429 = client_429.sdk().clone();
        client_429
            .execute(RequestClass::get(), {
                let attempt_starts = Arc::clone(&attempt_starts);
                let attempts_429 = Arc::clone(&attempts_429);
                move || {
                    let sdk_429 = sdk_429.clone();
                    let attempt_starts = Arc::clone(&attempt_starts);
                    let attempts_429 = Arc::clone(&attempts_429);
                    async move {
                        attempt_starts.lock().expect("timestamps mutex").push(Instant::now());
                        let call = attempts_429.fetch_add(1, Ordering::SeqCst);
                        let query = if call == 0 {
                            "first429"
                        } else {
                            "after429"
                        };
                        sdk_429
                            .list_items()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .q(query)
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                }
            })
            .await
            .expect("429 should retry once");

        assert_eq!(attempts_429.load(Ordering::SeqCst), 2);
        let starts = attempt_starts.lock().expect("timestamps mutex");
        assert_eq!(starts.len(), 2);
        let retry_gap = starts[1].duration_since(starts[0]);
        assert!(
            retry_gap >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
            "429 retry should honor Retry-After pause (gap={retry_gap:?}, expected at least {:?})",
            SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE)
        );
    }

    #[tokio::test]
    async fn raw_retry_after_on_final_attempt_pauses_following_request() {
        let server = httpmock::MockServer::start();
        server.mock(|when, then| {
            when.method(httpmock::Method::GET).path("/throttled");
            then.status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
        });

        let client = Client::new(Source::Remote, &server.base_url(), &one_attempt_policy());
        let http = reqwest::Client::new();
        let url = format!("{}/throttled", server.base_url());
        let make_request = || {
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await }
        };

        // One-attempt policy: the 429 is returned to the caller immediately,
        // but its `Retry-After` must still arm the pause gate.
        let first = client
            .execute_raw(RequestClass::get(), make_request)
            .await
            .expect("the final-attempt response is returned to the caller");
        assert_eq!(first.status(), 429);

        let second_start = Instant::now();
        let _ = client.execute_raw(RequestClass::get(), make_request).await;
        assert!(
            second_start.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
            "the request following a final-attempt Retry-After should wait out the pause"
        );
    }

    #[tokio::test]
    async fn retry_after_header_on_429_pauses_following_request() {
        let server = httpmock::MockServer::start();

        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("first429").zotero_api_version(3);
            then.into_inner().status(429).header(reqwest::header::RETRY_AFTER.as_str(), "1");
        });

        let item_after_pause = item("ABYZ2345", 12, "book", "After retry-after");
        let items_after_pause = vec![item_after_pause];
        server.list_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).q("after").zotero_api_version(3);
            then.ok(&items_after_pause.into()).into_inner().header(LAST_MODIFIED_VERSION_HEADER, "12");
        });

        let client = Client::new(Source::Remote, &server.base_url(), &one_attempt_policy());

        let sdk = client.sdk().clone();
        let _ = client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.list_items()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .q("first429")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await;

        let sdk = client.sdk().clone();
        let second_start = Instant::now();
        client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.list_items()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .q("after")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .expect("request after Retry-After pause should succeed");

        assert!(
            second_start.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
            "follow-up request should wait for Retry-After pause"
        );
    }

    #[tokio::test]
    async fn remote_backoff_header_on_success_pauses_following_request() {
        let server = httpmock::MockServer::start();

        let first = item("BCDE2345", 10, "book", "First");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"BCDE2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&first).into_inner().header("Backoff", "1");
        });
        let second = item("FGHK6789", 11, "book", "Second");
        server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"FGHK6789".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&second);
        });

        let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());
        let sdk = client.sdk().clone();
        client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.get_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key("BCDE2345")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .expect("first request should succeed");

        let sdk = client.sdk().clone();
        let second_start = Instant::now();
        client
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.get_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key("FGHK6789")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .expect("second request should succeed after pause");

        assert!(
            second_start.elapsed() >= SERVER_DIRECTED_PAUSE.saturating_sub(SCHEDULER_TOLERANCE),
            "follow-up request should wait for Backoff pause"
        );
    }

    #[tokio::test]
    async fn post_and_unprotected_mutations_do_not_retry_while_preconditioned_patch_delete_do_retry() {
        let server = httpmock::MockServer::start();

        // POST: never retried.
        server.create_items(|when, then| {
            when.library_type(types::LibraryType::Users).library_id(0).zotero_api_key("test-key").zotero_api_version(3);
            then.into_inner().status(500);
        });

        // PATCH with version precondition: retryable.
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"QRST2345".parse().expect("valid key"))
                .if_unmodified_since_version(1)
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"UVWX6789".parse().expect("valid key"))
                .if_unmodified_since_version(1)
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "2");
        });

        // DELETE with version precondition: retryable.
        server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"YZAB2345".parse().expect("valid key"))
                .if_unmodified_since_version(3)
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"CDEF6789".parse().expect("valid key"))
                .if_unmodified_since_version(3)
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.no_content().into_inner().header(LAST_MODIFIED_VERSION_HEADER, "4");
        });

        // Unprotected PATCH would be retried if allowed; it must not retry.
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"GHJK2345".parse().expect("valid key"))
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        server.patch_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"LMNP6789".parse().expect("valid key"))
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.no_content();
        });

        // Unprotected DELETE would be retried if allowed; it must not retry.
        server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"QRST6789".parse().expect("valid key"))
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.into_inner().status(500);
        });
        server.delete_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"UVWX2345".parse().expect("valid key"))
                .zotero_api_key("test-key")
                .zotero_api_version(3);
            then.no_content();
        });

        let client = Client::new(Source::Remote, &server.base_url(), &fast_remote_policy());

        let post_attempts = Arc::new(AtomicUsize::new(0));
        let sdk = client.sdk().clone();
        let post_result = client
            .execute(RequestClass::post(), {
                let post_attempts = Arc::clone(&post_attempts);
                move || {
                    let post_attempts = Arc::clone(&post_attempts);
                    let sdk = sdk.clone();
                    let payload = vec![item_data("book", "No Retry")];
                    async move {
                        post_attempts.fetch_add(1, Ordering::SeqCst);
                        sdk.create_items()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .zotero_api_key("test-key")
                            .zotero_api_version(3)
                            .body(payload)
                            .send()
                            .await
                    }
                }
            })
            .await;
        assert!(post_result.is_err());
        assert_eq!(post_attempts.load(Ordering::SeqCst), 1);

        let patch_attempts = Arc::new(AtomicUsize::new(0));
        let sdk = client.sdk().clone();
        let patch_payload = types::ItemPatch {
            title: Some("updated".to_owned()),
            ..Default::default()
        };
        client
            .execute(RequestClass::patch(true), {
                let patch_attempts = Arc::clone(&patch_attempts);
                move || {
                    let patch_attempts = Arc::clone(&patch_attempts);
                    let sdk = sdk.clone();
                    let patch_payload = patch_payload.clone();
                    async move {
                        let call = patch_attempts.fetch_add(1, Ordering::SeqCst);
                        let key = if call == 0 {
                            "QRST2345"
                        } else {
                            "UVWX6789"
                        };
                        sdk.patch_item()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .item_key(key)
                            .if_unmodified_since_version(1)
                            .zotero_api_key("test-key")
                            .zotero_api_version(3)
                            .body(patch_payload)
                            .send()
                            .await
                    }
                }
            })
            .await
            .expect("version-preconditioned patch should retry and succeed");
        assert_eq!(patch_attempts.load(Ordering::SeqCst), 2);

        let delete_attempts = Arc::new(AtomicUsize::new(0));
        let sdk = client.sdk().clone();
        client
            .execute(RequestClass::delete(true), {
                let delete_attempts = Arc::clone(&delete_attempts);
                move || {
                    let delete_attempts = Arc::clone(&delete_attempts);
                    let sdk = sdk.clone();
                    async move {
                        let call = delete_attempts.fetch_add(1, Ordering::SeqCst);
                        let key = if call == 0 {
                            "YZAB2345"
                        } else {
                            "CDEF6789"
                        };
                        sdk.delete_item()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .item_key(key)
                            .if_unmodified_since_version(3)
                            .zotero_api_key("test-key")
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                }
            })
            .await
            .expect("version-preconditioned delete should retry and succeed");
        assert_eq!(delete_attempts.load(Ordering::SeqCst), 2);

        let unprotected_patch_attempts = Arc::new(AtomicUsize::new(0));
        let sdk = client.sdk().clone();
        let unprotected_patch = types::ItemPatch {
            title: Some("unprotected".to_owned()),
            ..Default::default()
        };
        let unprotected_patch_result = client
            .execute(RequestClass::patch(false), {
                let unprotected_patch_attempts = Arc::clone(&unprotected_patch_attempts);
                move || {
                    let sdk = sdk.clone();
                    let unprotected_patch_attempts = Arc::clone(&unprotected_patch_attempts);
                    let unprotected_patch = unprotected_patch.clone();
                    async move {
                        let call = unprotected_patch_attempts.fetch_add(1, Ordering::SeqCst);
                        let key = if call == 0 {
                            "GHJK2345"
                        } else {
                            "LMNP6789"
                        };
                        sdk.patch_item()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .item_key(key)
                            .zotero_api_key("test-key")
                            .zotero_api_version(3)
                            .body(unprotected_patch)
                            .send()
                            .await
                    }
                }
            })
            .await;
        assert!(unprotected_patch_result.is_err());
        assert_eq!(unprotected_patch_attempts.load(Ordering::SeqCst), 1);

        let unprotected_delete_attempts = Arc::new(AtomicUsize::new(0));
        let sdk = client.sdk().clone();
        let unprotected_delete_result = client
            .execute(RequestClass::delete(false), {
                let unprotected_delete_attempts = Arc::clone(&unprotected_delete_attempts);
                move || {
                    let sdk = sdk.clone();
                    let unprotected_delete_attempts = Arc::clone(&unprotected_delete_attempts);
                    async move {
                        let call = unprotected_delete_attempts.fetch_add(1, Ordering::SeqCst);
                        let key = if call == 0 {
                            "QRST6789"
                        } else {
                            "UVWX2345"
                        };
                        sdk.delete_item()
                            .library_type(types::LibraryType::Users)
                            .library_id(0)
                            .item_key(key)
                            .zotero_api_key("test-key")
                            .zotero_api_version(3)
                            .send()
                            .await
                    }
                }
            })
            .await;
        assert!(unprotected_delete_result.is_err());
        assert_eq!(unprotected_delete_attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn remote_pause_is_isolated_to_remote_client_instance() {
        let remote_server = httpmock::MockServer::start();
        let local_server = httpmock::MockServer::start();

        let remote_item = item("REMT2345", 1, "book", "Remote");
        remote_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"REMT2345".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&remote_item).into_inner().header("Backoff", "1");
        });

        let local_item = item("LCAL6789", 1, "book", "Local");
        local_server.get_item(|when, then| {
            when.library_type(types::LibraryType::Users)
                .library_id(0)
                .item_key(&"LCAL6789".parse().expect("valid key"))
                .zotero_api_version(3);
            then.ok(&local_item);
        });

        let remote = Client::new(Source::Remote, &remote_server.base_url(), &fast_remote_policy());
        let local = Client::new(Source::Local, &local_server.base_url(), &local_policy());

        let sdk = remote.sdk().clone();
        remote
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.get_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key("REMT2345")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .expect("remote request should succeed and set pause");

        let sdk = local.sdk().clone();
        let local_start = Instant::now();
        local
            .execute(RequestClass::get(), move || {
                let sdk = sdk.clone();
                async move {
                    sdk.get_item()
                        .library_type(types::LibraryType::Users)
                        .library_id(0)
                        .item_key("LCAL6789")
                        .zotero_api_version(3)
                        .send()
                        .await
                }
            })
            .await
            .expect("local request should not inherit remote pause");

        assert!(local_start.elapsed() < Duration::from_millis(500));
    }
}

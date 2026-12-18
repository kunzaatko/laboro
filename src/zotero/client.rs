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
use tokio::sync::Mutex;

use crate::zotero::generated::zotero_web;

/// The transport that a [`Client`] targets. Drives a few policy distinctions
/// (e.g. Zotero `Backoff` pause handling is remote-only) and source tagging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Local Zotero API (reads, and writes from Zotero 10).
    Local,
    /// Web API (read and write fallback).
    Remote,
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
    /// Whether the request is "dialog-bearing" for local rate limiting.
    dialog: bool,
    /// Whether the request may be retried after a transient failure.
    retryable: bool,
    /// A create (`POST` of new objects with a write token or a library version precondition):
    /// retried only after statuses Zotero answers before processing (`429`, `503` with
    /// `Retry-After`), never after a transport error.
    create: bool,
}

impl RequestClass {
    /// A retryable `GET` (reads and health checks).
    pub fn get() -> Self {
        Self::new(true)
    }

    /// A retryable `HEAD`.
    ///
    /// Not yet used by current services; part of the full classification API.
    pub fn head() -> Self {
        Self::new(true)
    }

    /// A `POST`. Never retried: attachment uploads and authorizations are not
    /// safe to resend without an explicit Zotero idempotency contract.
    pub fn post() -> Self {
        Self::new(false)
    }

    /// A create `POST` carrying a `Zotero-Write-Token` or a library version precondition, either
    /// of which makes a repeat harmless (`design.md` D8 of `local-first-writes`). Retried after a
    /// `429`, or a `503` with `Retry-After`, the statuses where Zotero has not processed the
    /// request; never after a transport error, which may have reached Zotero.
    pub fn create() -> Self {
        Self {
            create: true,
            ..Self::new(false)
        }
    }

    /// A `PUT`, retryable only when a Zotero version precondition is present.
    ///
    /// Not yet used by current services; part of the full classification API.
    pub fn put(version_preconditioned: bool) -> Self {
        Self::new(version_preconditioned)
    }

    /// A `PATCH`, retryable only when a Zotero version precondition is present.
    pub fn patch(version_preconditioned: bool) -> Self {
        Self::new(version_preconditioned)
    }

    /// A `DELETE`, retryable only when a Zotero version precondition is
    /// present.
    pub fn delete(version_preconditioned: bool) -> Self {
        Self::new(version_preconditioned)
    }

    /// Marks this request as dialog-bearing (local rate limiting).
    ///
    /// Not yet used by current services (no current request is classified
    /// dialog-bearing); part of the full classification API.
    pub fn with_dialog(mut self) -> Self {
        self.dialog = true;
        self
    }

    fn new(retryable: bool) -> Self {
        Self {
            dialog: false,
            retryable,
            create: false,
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

/// Connect and request timeout of every Zotero request (except the local authorization prompt).
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// The longest server-directed pause (`Retry-After`, `Backoff`) a request waits out. A longer one
/// fails the request with the time to wait instead, and so does every request while it lasts.
pub(crate) const MAX_SERVER_PAUSE: Duration = Duration::from_secs(600);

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
        Self::with_headers(source, base_url, policy, reqwest::header::HeaderMap::new(), REQUEST_TIMEOUT)
    }

    /// [`Self::new`] with headers sent on every request (the local write API's
    /// `Zotero-Server-ID`) and a request timeout (the local authorization request waits for the
    /// user).
    pub(crate) fn with_headers(
        source: Source,
        base_url: &str,
        policy: &ClientPolicy,
        headers: reqwest::header::HeaderMap,
        timeout: Duration,
    ) -> Self {
        let semaphore = policy.concurrency.map(|n| Arc::new(tokio::sync::Semaphore::new(n)));
        let general_limiter = policy.general_quota.map(RateLimiter::direct);
        let dialog_limiter = policy.dialog_quota.map(RateLimiter::direct);
        // The generated `Client::new` became fallible in progenitor 0.17; build the transport (15 s timeouts by
        // default) here to keep this constructor infallible. A failing TLS backend panics inside `reqwest::Client::default`,
        // exactly as the previously generated constructor did.
        let http = reqwest::Client::builder()
            .connect_timeout(REQUEST_TIMEOUT)
            .timeout(timeout)
            .default_headers(headers)
            .build()
            .unwrap_or_default();
        Self {
            state: Arc::new(SharedState {
                sdk: zotero_web::Client::new_with_client(base_url, http),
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
            if let Some(wait) = self.pause_beyond_cap().await {
                return Err(rate_limited(wait));
            }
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
                    // Apply server-directed pauses regardless of whether the request will be
                    // retried, and whatever the status or how the generated SDK classified the
                    // response (most operations declare no `429`, so it arrives as an unexpected
                    // response): a `Retry-After` and a remote `Backoff` must block the client even
                    // when the request is non-retryable (e.g. POST) or out of attempts.
                    let retry_after = error_headers(&err).and_then(retry_after_header);
                    let backoff =
                        error_headers(&err).and_then(backoff_header).filter(|_| self.source == Source::Remote);
                    if let Some(dur) = retry_after.or(backoff) {
                        self.set_pause(dur).await;
                    }
                    // A pause longer than the cap is not slept through: the error, whose
                    // `Retry-After` says how long to wait, goes to the caller.
                    let beyond_cap = retry_after.or(backoff).is_some_and(|dur| dur > MAX_SERVER_PAUSE);
                    let retry = (class.retryable && is_transient(&err)) || (class.create && create_may_retry(&err));
                    if attempt < total && retry && !beyond_cap {
                        let delay = self.backoff_delay(attempt);
                        tokio::time::sleep(delay).await;
                        // Loop again for the next attempt; it first waits out the pause gate.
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
                    let beyond_cap = retry_after_header(response.headers()).is_some_and(|dur| dur > MAX_SERVER_PAUSE);
                    if status.is_success()
                        || !class.retryable
                        || attempt >= total
                        || !status_is_retryable(status)
                        || beyond_cap
                    {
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

    /// The remaining pause when it is longer than [`MAX_SERVER_PAUSE`].
    async fn pause_beyond_cap(&self) -> Option<Duration> {
        let guard = self.state.pause_until.lock().await;
        let remaining = guard.map(|until| until.saturating_duration_since(Instant::now()))?;
        (remaining > MAX_SERVER_PAUSE).then_some(remaining)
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
                    // Never slept through: `execute` fails such requests before they get here, and
                    // the raw and upload paths send and get Zotero's own answer.
                    Some(p) if p > now + MAX_SERVER_PAUSE => None,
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
        // Full jitter needs no statistical quality; a random UUID is an existing entropy source.
        let ms = uuid::Uuid::new_v4().as_u128() % (upper_ms + 1);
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

/// Whether a failed create may be resent: Zotero answered `429`, or `503` with `Retry-After`,
/// without processing it. Transport errors and other statuses are final.
fn create_may_retry<T>(err: &zotero_web::Error<T>) -> bool {
    match err.status().map(|status| status.as_u16()) {
        Some(429) => true,
        Some(503) => error_headers(err).and_then(retry_after_header).is_some(),
        _ => false,
    }
}

/// The error a request gets while the client is paused for longer than [`MAX_SERVER_PAUSE`]: a
/// `429` whose `Retry-After` is the remaining pause, as Zotero would answer it.
fn rate_limited(wait: Duration) -> zotero_web::Error<()> {
    let mut headers = reqwest::header::HeaderMap::new();
    // Round up, so the caller never retries a second early.
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    headers.insert(reqwest::header::RETRY_AFTER, reqwest::header::HeaderValue::from(seconds));
    zotero_web::Error::ErrorResponse(zotero_web::ResponseValue::new(
        (),
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        headers,
    ))
}

/// The response headers of a failed request, whether the generated SDK declared its status
/// (`ErrorResponse`) or not (`UnexpectedResponse`).
pub(crate) fn error_headers<T>(err: &zotero_web::Error<T>) -> Option<&reqwest::header::HeaderMap> {
    match err {
        zotero_web::Error::ErrorResponse(response) => Some(response.headers()),
        zotero_web::Error::UnexpectedResponse(response) => Some(response.headers()),
        _ => None,
    }
}

/// Extracts a valid `Retry-After` header value from a response header map.
pub(crate) fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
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

#[cfg(test)]
mod tests;

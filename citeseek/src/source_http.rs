// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Shared HTTP plumbing for every metadata source: per-source FIFO rate
//! limiter (spacing + concurrency + optional burst/window), retry with
//! `Retry-After`/backoff, circuit breaker, quota block, cancellation, local
//! redacted error logging, and notification queueing.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use reqwest::StatusCode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex, Notify};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::errors::AppError;
use crate::models::Source;
pub use crate::source_config::MAX_RETRY_WAIT;
use crate::source_config::{
    CIRCUIT_BREAKER_COOLDOWN, CIRCUIT_BREAKER_THRESHOLD, LimiterConfig, MAX_RETRIES,
    RATE_RECOVERY_SUCCESSES, source_display_name,
};
pub use crate::source_config::{DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT};
use crate::source_error::{
    ErrorKind, SourceError, backoff_delay, classify_http, classify_transport, notification_for,
    parse_retry_after, retry_wait_exceeded,
};
use crate::source_log::{SourceLogEntry, log_entry, push_notice, sanitize_endpoint};

pub const USER_AGENT: &str = concat!(
    "CiteSeek/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/gibrandevlab/CITESEEK)"
);

tokio::task_local! {
    /// Cancellation token for the search currently running on this task.
    pub static SEARCH_CANCEL: CancellationToken;
}

pub fn current_cancel() -> Option<CancellationToken> {
    SEARCH_CANCEL.try_with(|token| token.clone()).ok()
}

pub fn is_cancelled() -> bool {
    current_cancel().is_some_and(|token| token.is_cancelled())
}

fn cancelled_error(label: &str, source: Source) -> AppError {
    AppError::Source(Box::new(SourceError::new(
        source,
        ErrorKind::Cancelled,
        format!("{label} dibatalkan"),
    )))
}

/// Sleep that wakes up early when the search is cancelled.
pub(crate) async fn sleep_or_cancel(
    duration: Duration,
    label: &str,
    source: Source,
) -> Result<(), AppError> {
    if duration.is_zero() {
        return Ok(());
    }
    match current_cancel() {
        Some(token) => {
            tokio::select! {
                _ = tokio::time::sleep(duration) => Ok(()),
                _ = token.cancelled() => Err(cancelled_error(label, source)),
            }
        }
        None => {
            tokio::time::sleep(duration).await;
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Concurrency gate (limit can be changed at runtime from provider headers)
// ---------------------------------------------------------------------------

struct GateState {
    limit: usize,
    active: usize,
}

struct ConcurrencyGate {
    state: StdMutex<GateState>,
    notify: Notify,
}

impl ConcurrencyGate {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            state: StdMutex::new(GateState {
                limit: limit.max(1),
                active: 0,
            }),
            notify: Notify::new(),
        })
    }

    async fn acquire(self: &Arc<Self>) -> GatePermit {
        loop {
            let notified = self.notify.notified();
            {
                let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
                if state.active < state.limit {
                    state.active += 1;
                    return GatePermit { gate: self.clone() };
                }
            }
            notified.await;
        }
    }

    fn set_limit(&self, limit: usize) {
        let limit = limit.max(1);
        {
            let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
            state.limit = limit;
        }
        for _ in 0..limit.min(32) {
            self.notify.notify_one();
        }
    }
}

struct GatePermit {
    gate: Arc<ConcurrencyGate>,
}

impl std::fmt::Debug for GatePermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GatePermit")
    }
}

impl Drop for GatePermit {
    fn drop(&mut self) {
        let mut state = self
            .gate
            .state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.active = state.active.saturating_sub(1);
        drop(state);
        self.gate.notify.notify_one();
    }
}

// ---------------------------------------------------------------------------
// Rate limiter
// ---------------------------------------------------------------------------

struct Bucket {
    tokens: f64,
    last_refill: Instant,
    not_before: Instant,
    window_times: VecDeque<Instant>,
}

#[derive(Debug, Clone, Serialize)]
#[allow(dead_code)]
pub struct LimiterStatus {
    pub source: String,
    pub interval_ms: u64,
    pub min_interval_ms: u64,
    pub max_in_flight: usize,
    pub consecutive_failures: u32,
    pub cooldown_remaining_ms: u64,
    pub quota_remaining_ms: u64,
    pub has_key: bool,
}

struct BreakState {
    failures: u32,
    cooldown_until: Option<Instant>,
    quota_until: Option<Instant>,
    success_streak: u32,
}

/// Per-source limiter. All requests to one source go through the same queue.
pub struct RateLimiter {
    source: Source,
    label: &'static str,
    interval_ms: AtomicU64,
    min_interval_ms: AtomicU64,
    max_interval_ms: AtomicU64,
    burst: usize,
    window: Option<(usize, Duration)>,
    gate: Arc<ConcurrencyGate>,
    bucket: Mutex<Bucket>,
    break_state: StdMutex<BreakState>,
    has_key: AtomicBool,
}

impl RateLimiter {
    /// Legacy constructor used by unit tests: unlimited concurrency.
    pub fn new(interval: Duration) -> Self {
        Self::build(
            Source::Upload,
            LimiterConfig {
                min_interval: interval,
                max_interval: Duration::from_secs(60),
                max_in_flight: usize::MAX,
                burst: 1,
                window: None,
            },
            false,
        )
    }

    pub fn sequential(interval: Duration) -> Self {
        Self::with_max_in_flight(interval, 1)
    }

    pub fn with_max_in_flight(interval: Duration, max_in_flight: usize) -> Self {
        Self::build(
            Source::Upload,
            LimiterConfig::new(interval, max_in_flight.max(1), 1, None),
            false,
        )
    }

    pub fn for_source(source: Source, config: LimiterConfig, has_key: bool) -> Self {
        Self::build(source, config, has_key)
    }

    fn build(source: Source, config: LimiterConfig, has_key: bool) -> Self {
        let interval_ms = config.min_interval.as_millis().max(1) as u64;
        Self {
            source,
            label: source_display_name(source),
            interval_ms: AtomicU64::new(interval_ms),
            min_interval_ms: AtomicU64::new(interval_ms),
            max_interval_ms: AtomicU64::new(
                config.max_interval.as_millis().max(interval_ms as u128) as u64,
            ),
            burst: config.burst.max(1),
            window: config.window,
            gate: ConcurrencyGate::new(config.max_in_flight),
            bucket: Mutex::new(Bucket {
                tokens: config.burst.max(1) as f64,
                last_refill: Instant::now(),
                not_before: Instant::now(),
                window_times: VecDeque::new(),
            }),
            break_state: StdMutex::new(BreakState {
                failures: 0,
                cooldown_until: None,
                quota_until: None,
                success_streak: 0,
            }),
            has_key: AtomicBool::new(has_key),
        }
    }

    pub fn source(&self) -> Source {
        self.source
    }

    pub fn has_key(&self) -> bool {
        self.has_key.load(Ordering::SeqCst)
    }

    /// Apply new settings (e.g. user just pasted an API key).
    pub fn reconfigure(&self, config: LimiterConfig, has_key: bool) {
        let interval_ms = config.min_interval.as_millis().max(1) as u64;
        self.min_interval_ms.store(interval_ms, Ordering::SeqCst);
        self.interval_ms.store(interval_ms, Ordering::SeqCst);
        self.max_interval_ms.store(
            config.max_interval.as_millis().max(interval_ms as u128) as u64,
            Ordering::SeqCst,
        );
        self.has_key.store(has_key, Ordering::SeqCst);
        self.gate.set_limit(config.max_in_flight);
    }

    pub fn current_interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms.load(Ordering::SeqCst))
    }

    /// Honour provider-supplied rate/concurrency headers when they are present.
    pub fn apply_provider_limits(&self, interval: Option<Duration>, concurrency: Option<usize>) {
        if let Some(interval) = interval {
            let ms = interval.as_millis().max(1) as u64;
            self.interval_ms.store(ms, Ordering::SeqCst);
            self.min_interval_ms.store(ms, Ordering::SeqCst);
            self.max_interval_ms
                .store(ms.saturating_mul(4).max(1000), Ordering::SeqCst);
        }
        if let Some(concurrency) = concurrency {
            self.gate.set_limit(concurrency);
        }
    }

    #[allow(dead_code)]
    pub fn status(&self) -> LimiterStatus {
        let state = self
            .break_state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let now = Instant::now();
        LimiterStatus {
            source: self.source.as_str().to_string(),
            interval_ms: self.interval_ms.load(Ordering::SeqCst),
            min_interval_ms: self.min_interval_ms.load(Ordering::SeqCst),
            max_in_flight: self
                .gate
                .state
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .limit,
            consecutive_failures: state.failures,
            cooldown_remaining_ms: state
                .cooldown_until
                .map(|until| until.saturating_duration_since(now).as_millis() as u64)
                .unwrap_or(0),
            quota_remaining_ms: state
                .quota_until
                .map(|until| until.saturating_duration_since(now).as_millis() as u64)
                .unwrap_or(0),
            has_key: self.has_key(),
        }
    }

    fn check_blocked(&self) -> Result<(), AppError> {
        let now = Instant::now();
        let mut state = self
            .break_state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(until) = state.quota_until {
            if now < until {
                return Err(AppError::Source(Box::new(SourceError::new(
                    self.source,
                    ErrorKind::QuotaExhausted,
                    format!(
                        "{}: kuota harian habis, dihentikan sampai reset",
                        self.label
                    ),
                ))));
            }
            state.quota_until = None;
        }
        if let Some(until) = state.cooldown_until {
            if now < until {
                return Err(AppError::Source(Box::new(SourceError::new(
                    self.source,
                    ErrorKind::CircuitOpen,
                    format!(
                        "{}: circuit breaker aktif setelah {} kegagalan berturut-turut",
                        self.label, CIRCUIT_BREAKER_THRESHOLD
                    ),
                ))));
            }
            state.cooldown_until = None;
            state.failures = 0;
        }
        Ok(())
    }

    /// Wait for a concurrency slot, the token-bucket spacing, and the optional
    /// sliding window. FIFO is preserved by holding the bucket lock while
    /// sleeping; the permit stays alive until the response body is consumed.
    async fn acquire(&self) -> Result<GatePermit, AppError> {
        self.check_blocked()?;
        let permit = match current_cancel() {
            Some(token) => {
                tokio::select! {
                    permit = self.gate.acquire() => permit,
                    _ = token.cancelled() => return Err(cancelled_error(self.label, self.source)),
                }
            }
            None => self.gate.acquire().await,
        };
        // Re-check after waiting for a concurrency slot.
        self.check_blocked()?;
        let mut bucket = self.bucket.lock().await;
        loop {
            if is_cancelled() {
                return Err(cancelled_error(self.label, self.source));
            }
            self.check_blocked()?;
            let now = Instant::now();
            let interval = self.current_interval();
            // Refill tokens.
            let elapsed = now.saturating_duration_since(bucket.last_refill);
            let rate = 1.0 / interval.as_secs_f64().max(0.001);
            bucket.tokens = (bucket.tokens + elapsed.as_secs_f64() * rate).min(self.burst as f64);
            bucket.last_refill = now;

            let mut wait = Duration::ZERO;
            if bucket.not_before > now {
                wait = bucket.not_before - now;
            }
            if self.window.is_some() {
                // Housekeeping is done below once the token is available.
            }
            if wait.is_zero() {
                if bucket.tokens < 1.0 {
                    let missing = 1.0 - bucket.tokens;
                    wait = Duration::from_secs_f64((missing / rate).max(0.0));
                } else if let Some((limit, window)) = self.window {
                    while bucket
                        .window_times
                        .front()
                        .is_some_and(|first| now.saturating_duration_since(*first) >= window)
                    {
                        bucket.window_times.pop_front();
                    }
                    if bucket.window_times.len() >= limit {
                        if let Some(first) = bucket.window_times.front() {
                            let until = *first + window;
                            wait = until.saturating_duration_since(now);
                        }
                    }
                }
            }
            if wait.is_zero() {
                bucket.tokens -= 1.0;
                if self.window.is_some() {
                    bucket.window_times.push_back(now);
                }
                return Ok(permit);
            }
            // Sleep while holding the bucket lock so waiters start in FIFO
            // order and cannot starve each other.
            if let Some(token) = current_cancel() {
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = token.cancelled() => return Err(cancelled_error(self.label, self.source)),
                }
            } else {
                tokio::time::sleep(wait).await;
            }
        }
    }

    async fn on_success(&self) {
        let mut state = self
            .break_state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.failures = 0;
        state.cooldown_until = None;
        state.success_streak = state.success_streak.saturating_add(1);
        if state.success_streak >= RATE_RECOVERY_SUCCESSES {
            state.success_streak = 0;
            let current = self.interval_ms.load(Ordering::SeqCst);
            let min = self.min_interval_ms.load(Ordering::SeqCst);
            if current > min {
                let next = ((current as f64) * 0.75).round() as u64;
                self.interval_ms.store(next.max(min), Ordering::SeqCst);
            }
        }
    }

    /// Record a retryable failure. Returns true when the circuit just opened.
    async fn on_failure(&self, retry_after: Option<Duration>) -> bool {
        let current = self.interval_ms.load(Ordering::SeqCst);
        let max = self.max_interval_ms.load(Ordering::SeqCst);
        let min = self.min_interval_ms.load(Ordering::SeqCst);
        // 429/5xx: halve the rate (double the spacing), capped.
        let throttled = current.saturating_mul(2).min(max).max(min);
        self.interval_ms.store(throttled, Ordering::SeqCst);

        if let Some(delay) = retry_after {
            let mut bucket = self.bucket.lock().await;
            bucket.not_before = Instant::now() + delay;
            bucket.tokens = 0.0;
        }

        let mut state = self
            .break_state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.failures = state.failures.saturating_add(1);
        state.success_streak = 0;
        if state.failures >= CIRCUIT_BREAKER_THRESHOLD {
            let cooldown = retry_after.unwrap_or(CIRCUIT_BREAKER_COOLDOWN);
            state.cooldown_until = Some(Instant::now() + cooldown);
            state.failures = 0;
            return true;
        }
        false
    }

    /// Stop calling this source until the daily quota resets.
    pub async fn block_until(&self, until: Instant) {
        let mut state = self
            .break_state
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        state.quota_until = Some(until);
    }

    async fn block_quota(&self, retry_after: Option<Duration>) {
        let until = match retry_after {
            Some(delay) => Instant::now() + delay,
            None => {
                Instant::now()
                    + next_utc_midnight()
                        .signed_duration_since(chrono::Utc::now())
                        .to_std()
                        .unwrap_or_else(|_| Duration::from_secs(3600))
            }
        };
        self.block_until(until).await;
    }
}

/// Duration until the next UTC midnight (when OpenAlex daily budgets reset).
fn next_utc_midnight() -> chrono::DateTime<chrono::Utc> {
    use chrono::{Duration as ChronoDuration, TimeZone, Utc};
    let now = Utc::now();
    let tomorrow = now.date_naive() + ChronoDuration::days(1);
    Utc.from_utc_datetime(&tomorrow.and_hms_opt(0, 0, 0).expect("midnight is valid"))
}

pub fn user_agent(_contact_email: &str) -> String {
    USER_AGENT.to_string()
}

/// Build a User-Agent that includes a contact address for providers that use
/// it (Crossref polite pool). Falls back to the plain app UA when empty.
pub fn user_agent_with_contact(contact_email: &str) -> String {
    let email = contact_email.trim();
    if email.is_empty() {
        USER_AGENT.to_string()
    } else {
        format!("{USER_AGENT} (mailto:{email})")
    }
}

/// Response kept together with the source's concurrency permit so an
/// in-flight slot is not released until the body finishes reading.
#[derive(Debug)]
pub struct SourceResponse {
    response: reqwest::Response,
    _permit: Option<GatePermit>,
}

impl SourceResponse {
    #[allow(dead_code)]
    pub fn status(&self) -> StatusCode {
        self.response.status()
    }

    pub fn headers(&self) -> &reqwest::header::HeaderMap {
        self.response.headers()
    }

    pub async fn json<T: DeserializeOwned>(self) -> Result<T, reqwest::Error> {
        let Self { response, _permit } = self;
        response.json::<T>().await
    }

    pub async fn text(self) -> Result<String, reqwest::Error> {
        let Self { response, _permit } = self;
        response.text().await
    }
}

fn request_endpoint(builder: &reqwest::RequestBuilder) -> Option<String> {
    let request = builder.try_clone()?.build().ok()?;
    Some(sanitize_endpoint(request.url().as_str()))
}

fn request_id_from_headers(headers: &reqwest::header::HeaderMap) -> Option<String> {
    for name in [
        "x-request-id",
        "request-id",
        "x-amzn-requestid",
        "x-correlation-id",
    ] {
        if let Some(value) = headers.get(name)
            && let Ok(text) = value.to_str()
            && !text.trim().is_empty()
        {
            return Some(text.trim().to_string());
        }
    }
    None
}

fn log_failure(
    limiter: &RateLimiter,
    level: &str,
    endpoint: &str,
    kind: ErrorKind,
    status: Option<u16>,
    retries: u32,
    duration: Duration,
    request_id: Option<String>,
    message: &str,
) {
    let entry = SourceLogEntry::new(
        level,
        limiter.source(),
        endpoint.to_string(),
        kind,
        status,
        retries,
        duration,
    )
    .with_request_id(request_id)
    .with_message(message.to_string());
    log_entry(&entry);
    if level == "ERROR" {
        let source = limiter.source();
        let has_key = limiter.has_key();
        if let Some((severity, text)) = notification_for(source, kind, has_key) {
            // Network offline, quota, auth, rate limit: queue with anti-spam.
            if kind != ErrorKind::CircuitOpen {
                push_notice(source, kind, severity, text);
            }
        }
    }
}

fn notify_circuit_open(limiter: &RateLimiter) {
    let source = limiter.source();
    if let Some((severity, text)) =
        notification_for(source, ErrorKind::CircuitOpen, limiter.has_key())
    {
        push_notice(source, ErrorKind::CircuitOpen, severity, text);
    }
}

/// Send a request through a source's limiter, retrying transient failures.
pub async fn send_with_retry<F>(
    limiter: &RateLimiter,
    retry_delay: Duration,
    label: &str,
    build: F,
) -> Result<SourceResponse, AppError>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    send_with_retry_budget(limiter, retry_delay, MAX_RETRY_WAIT, label, build).await
}

pub async fn send_with_retry_budget<F>(
    limiter: &RateLimiter,
    retry_delay: Duration,
    max_wait: Duration,
    label: &str,
    mut build: F,
) -> Result<SourceResponse, AppError>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    let source = limiter.source();
    let started_at = Instant::now();
    let mut attempt: u32 = 0; // retries already used
    let mut waited = Duration::ZERO;
    let mut endpoint = String::new();
    loop {
        if is_cancelled() {
            return Err(cancelled_error(label, source));
        }
        let permit = match limiter.acquire().await {
            Ok(permit) => permit,
            Err(err) => {
                if let AppError::Source(source_error) = &err {
                    let kind = source_error.kind;
                    log_failure(
                        limiter,
                        "WARN",
                        &endpoint,
                        kind,
                        source_error.status,
                        attempt,
                        started_at.elapsed(),
                        None,
                        &source_error.message,
                    );
                }
                return Err(err);
            }
        };
        let builder = build();
        if endpoint.is_empty() {
            endpoint = request_endpoint(&builder).unwrap_or_default();
        }
        let response_result = match current_cancel() {
            Some(token) => {
                tokio::select! {
                    result = builder.send() => Some(result),
                    _ = token.cancelled() => None,
                }
            }
            None => Some(builder.send().await),
        };
        let Some(response_result) = response_result else {
            drop(permit);
            return Err(cancelled_error(label, source));
        };
        match response_result {
            Ok(response) => {
                let status = response.status();
                let request_id = request_id_from_headers(response.headers());
                if status.is_success() {
                    limiter.on_success().await;
                    return Ok(SourceResponse {
                        response,
                        _permit: Some(permit),
                    });
                }
                let retry_after = parse_retry_after(response.headers());
                let body = response.text().await.unwrap_or_default();
                drop(permit);
                let snippet: String = body.chars().take(2048).collect();
                let kind = classify_http(source, status, &snippet);
                let attempt_duration = started_at.elapsed();
                let has_retry_budget = attempt < MAX_RETRIES;

                if kind == ErrorKind::QuotaExhausted
                    || kind == ErrorKind::AuthRequired
                    || kind == ErrorKind::KeyInvalid
                {
                    let message = if kind == ErrorKind::QuotaExhausted {
                        format!(
                            "{label} HTTP {status} (kuota/budget habis, dihentikan sampai reset)"
                        )
                    } else {
                        format!("{label} HTTP {status} (autentikasi/API key ditolak)")
                    };
                    if kind == ErrorKind::QuotaExhausted {
                        limiter.block_quota(retry_after).await;
                    }
                    log_failure(
                        limiter,
                        "ERROR",
                        &endpoint,
                        kind,
                        Some(status.as_u16()),
                        attempt,
                        attempt_duration,
                        request_id,
                        &message,
                    );
                    return Err(AppError::Source(Box::new(
                        SourceError::new(source, kind, message)
                            .with_status(status.as_u16())
                            .with_retry_after(retry_after),
                    )));
                }

                if kind.is_retryable() {
                    let opened = limiter.on_failure(retry_after).await;
                    if opened {
                        notify_circuit_open(limiter);
                    }
                    if has_retry_budget {
                        let delay =
                            retry_after.unwrap_or_else(|| backoff_delay(retry_delay, attempt));
                        if retry_wait_exceeded(waited, delay)
                            || waited.saturating_add(delay) > max_wait
                        {
                            let message = format!(
                                "{label} HTTP {status} setelah {} percobaan (batas waktu tunggu retry tercapai)",
                                attempt + 1
                            );
                            log_failure(
                                limiter,
                                "ERROR",
                                &endpoint,
                                kind,
                                Some(status.as_u16()),
                                attempt,
                                attempt_duration,
                                request_id,
                                &message,
                            );
                            return Err(AppError::Source(Box::new(
                                SourceError::new(source, kind, message)
                                    .with_status(status.as_u16())
                                    .with_retry_after(retry_after),
                            )));
                        }
                        tracing::warn!(
                            %status,
                            source = label,
                            attempt = attempt + 1,
                            delay_ms = delay.as_millis() as u64,
                            "sumber gagal sementara, mencoba ulang"
                        );
                        log_failure(
                            limiter,
                            "ERROR",
                            &endpoint,
                            kind,
                            Some(status.as_u16()),
                            attempt,
                            attempt_duration,
                            request_id.clone(),
                            &format!("{label} HTTP {status}, mencoba ulang"),
                        );
                        if let Err(err) = sleep_or_cancel(delay, label, source).await {
                            return Err(err);
                        }
                        waited += delay;
                        attempt += 1;
                        continue;
                    }
                    let message =
                        format!("{label} HTTP {status} setelah {} percobaan", attempt + 1);
                    log_failure(
                        limiter,
                        "ERROR",
                        &endpoint,
                        kind,
                        Some(status.as_u16()),
                        attempt,
                        attempt_duration,
                        request_id,
                        &message,
                    );
                    return Err(AppError::Source(Box::new(
                        SourceError::new(source, kind, message)
                            .with_status(status.as_u16())
                            .with_retry_after(retry_after),
                    )));
                }

                // Non-retryable client errors (400/404/...): log, never retry.
                let level = if matches!(kind, ErrorKind::BadRequest | ErrorKind::NotFound) {
                    "INFO"
                } else {
                    "WARN"
                };
                let message = format!("{label} HTTP {status}");
                log_failure(
                    limiter,
                    level,
                    &endpoint,
                    kind,
                    Some(status.as_u16()),
                    attempt,
                    attempt_duration,
                    request_id,
                    &message,
                );
                return Err(AppError::Source(Box::new(
                    SourceError::new(source, kind, message).with_status(status.as_u16()),
                )));
            }
            Err(err) => {
                drop(permit);
                let kind = classify_transport(&err);
                let attempt_duration = started_at.elapsed();
                // Network failures never count toward the circuit breaker.
                if attempt < 1 && attempt < MAX_RETRIES {
                    let delay = backoff_delay(retry_delay, attempt);
                    if waited.saturating_add(delay) > max_wait {
                        let message = format!(
                            "{label} gagal dihubungi: {err} (batas waktu tunggu retry tercapai)"
                        );
                        log_failure(
                            limiter,
                            "WARN",
                            &endpoint,
                            kind,
                            None,
                            attempt,
                            attempt_duration,
                            None,
                            &message,
                        );
                        return Err(AppError::Source(Box::new(SourceError::new(
                            source, kind, message,
                        ))));
                    }
                    log_failure(
                        limiter,
                        "WARN",
                        &endpoint,
                        kind,
                        None,
                        attempt,
                        attempt_duration,
                        None,
                        &format!("{label} gagal dihubungi: {err}, mencoba ulang"),
                    );
                    if let Err(err) = sleep_or_cancel(delay, label, source).await {
                        return Err(err);
                    }
                    waited += delay;
                    attempt += 1;
                    continue;
                }
                let message = format!("{label} gagal dihubungi: {err}");
                log_failure(
                    limiter,
                    "ERROR",
                    &endpoint,
                    kind,
                    None,
                    attempt,
                    attempt_duration,
                    None,
                    &message,
                );
                return Err(AppError::Source(Box::new(SourceError::new(
                    source, kind, message,
                ))));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn sequential_limiter_caps_in_flight_and_spaces_starts() {
        let limiter = Arc::new(RateLimiter::sequential(Duration::from_millis(60)));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let limiter = limiter.clone();
            let active = active.clone();
            let max_active = max_active.clone();
            let starts = starts.clone();
            handles.push(tokio::spawn(async move {
                let _permit = limiter.acquire().await.unwrap();
                starts.lock().await.push(Instant::now());
                let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now_active, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(20)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
        let starts = starts.lock().await;
        let mut sorted = starts.clone();
        sorted.sort();
        for pair in sorted.windows(2) {
            assert!(
                pair[1].duration_since(pair[0]) >= Duration::from_millis(50),
                "request start terlalu rapat: {:?}",
                pair[1].duration_since(pair[0])
            );
        }
    }

    #[tokio::test]
    async fn limiter_allows_configured_concurrency_and_fifo_order() {
        let limiter = Arc::new(RateLimiter::for_source(
            Source::Doaj,
            LimiterConfig::new(Duration::from_millis(10), 3, 1, None),
            false,
        ));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..6 {
            let limiter = limiter.clone();
            let active = active.clone();
            let max_active = max_active.clone();
            handles.push(tokio::spawn(async move {
                let _permit = limiter.acquire().await.unwrap();
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                active.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert!(
            max_active.load(Ordering::SeqCst) <= 3,
            "concurrency cap dilanggar: {}",
            max_active.load(Ordering::SeqCst)
        );
        assert!(max_active.load(Ordering::SeqCst) > 1);
    }

    #[test]
    fn limiter_reduces_rate_on_429_and_recovers_slowly() {
        let limiter = RateLimiter::for_source(
            Source::SemanticScholar,
            LimiterConfig::new(Duration::from_millis(500), 1, 1, None),
            false,
        );
        assert_eq!(limiter.current_interval(), Duration::from_millis(500));
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            limiter.on_failure(None).await;
            assert_eq!(limiter.current_interval(), Duration::from_millis(1000));
            for _ in 0..RATE_RECOVERY_SUCCESSES {
                limiter.on_success().await;
            }
            assert_eq!(limiter.current_interval(), Duration::from_millis(750));
        });
    }

    #[tokio::test]
    async fn circuit_breaker_opens_after_five_failures_and_skips_requests() {
        let limiter = RateLimiter::for_source(
            Source::Arxiv,
            LimiterConfig::new(Duration::from_millis(1), 1, 1, None),
            false,
        );
        for _ in 0..4 {
            assert!(!limiter.on_failure(None).await);
        }
        assert!(
            limiter.on_failure(None).await,
            "failure kelima membuka circuit"
        );
        let error = limiter
            .acquire()
            .await
            .err()
            .expect("circuit harus terbuka");
        let kind = match error {
            AppError::Source(source_error) => source_error.kind,
            other => panic!("error tak terduga: {other}"),
        };
        assert_eq!(kind, ErrorKind::CircuitOpen);
    }

    #[tokio::test]
    async fn quota_block_stops_requests_until_reset() {
        let limiter = RateLimiter::for_source(
            Source::OpenAlex,
            LimiterConfig::new(Duration::from_millis(1), 1, 1, None),
            false,
        );
        limiter
            .block_until(Instant::now() + Duration::from_secs(60))
            .await;
        let error = limiter
            .acquire()
            .await
            .err()
            .expect("kuota harus memblokir");
        let kind = match error {
            AppError::Source(source_error) => source_error.kind,
            other => panic!("error tak terduga: {other}"),
        };
        assert_eq!(kind, ErrorKind::QuotaExhausted);
    }

    #[tokio::test]
    async fn honors_retry_after_header_on_429() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/limited"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/limited"))
            .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;
        let limiter = RateLimiter::new(Duration::from_millis(0));
        let http = reqwest::Client::new();
        let url = format!("{}/limited", server.uri());
        let started = Instant::now();
        let response =
            send_with_retry(&limiter, Duration::from_millis(1), "Uji", || http.get(&url))
                .await
                .unwrap();
        assert_eq!(response.status(), 200);
        assert!(
            started.elapsed() >= Duration::from_millis(900),
            "Retry-After 1 detik harus dihormati, elapsed {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn fails_fast_when_retry_wait_cap_is_hit() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/limited"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "60"))
            .mount(&server)
            .await;
        let limiter = RateLimiter::new(Duration::from_millis(0));
        let http = reqwest::Client::new();
        let url = format!("{}/limited", server.uri());
        let started = Instant::now();
        let error = send_with_retry_budget(
            &limiter,
            Duration::from_millis(1),
            Duration::from_millis(50),
            "Uji",
            || http.get(&url),
        )
        .await
        .expect_err("batas waktu harus memicu kegagalan");
        assert!(error.to_string().contains("HTTP 429"));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn non_retryable_client_errors_are_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/bad"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&server)
            .await;
        let limiter = RateLimiter::new(Duration::from_millis(0));
        let http = reqwest::Client::new();
        let url = format!("{}/bad", server.uri());
        let error = send_with_retry(&limiter, Duration::from_millis(1), "Uji", || http.get(&url))
            .await
            .expect_err("harus gagal");
        assert!(error.to_string().contains("HTTP 400"));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn openalex_429_blocks_quota_without_retry() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let limiter = RateLimiter::for_source(
            Source::OpenAlex,
            LimiterConfig::new(Duration::from_millis(0), 1, 1, None),
            false,
        );
        let http = reqwest::Client::new();
        let url = format!("{}/works", server.uri());
        let error = send_with_retry(&limiter, Duration::from_millis(1), "OpenAlex", || {
            http.get(&url)
        })
        .await
        .expect_err("kuota habis");
        assert!(matches!(error, AppError::Source(_)));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        // Subsequent calls fail fast without touching the network.
        let _ = send_with_retry(&limiter, Duration::from_millis(1), "OpenAlex", || {
            http.get(&url)
        })
        .await
        .expect_err("masih diblokir");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[test]
    fn user_agent_has_app_version_and_repo_url() {
        assert!(USER_AGENT.starts_with("CiteSeek/"));
        assert!(USER_AGENT.contains(env!("CARGO_PKG_VERSION")));
        assert!(USER_AGENT.contains("https://github.com/"));
        assert_eq!(
            user_agent_with_contact("a@b.c").contains("mailto:a@b.c"),
            true
        );
    }
}

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use crate::errors::AppError;

pub const MAX_RETRIES: u32 = 3;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(500);
/// Batas total jeda retry per panggilan sumber. Saat terlampaui, sumber
/// dianggap gagal sementara sumber lain tetap dipakai.
pub const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);
pub const USER_AGENT: &str = concat!(
    "CiteSeek/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/gibrandevlab/CITESEEK)"
);

/// Per-source rate limiter: minimum interval between request starts and,
/// when configured, a cap on in-flight requests. Sources without a cap keep
/// the old interval-only behavior.
pub struct RateLimiter {
    interval: Duration,
    next_allowed: Mutex<Instant>,
    permits: Option<Arc<Semaphore>>,
}

impl RateLimiter {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            next_allowed: Mutex::new(Instant::now()),
            permits: None,
        }
    }

    /// Sequential mode: at most one in-flight request for this source.
    pub fn sequential(interval: Duration) -> Self {
        Self::with_max_in_flight(interval, 1)
    }

    pub fn with_max_in_flight(interval: Duration, max_in_flight: usize) -> Self {
        Self {
            interval,
            next_allowed: Mutex::new(Instant::now()),
            permits: Some(Arc::new(Semaphore::new(max_in_flight.max(1)))),
        }
    }

    /// Wait for a concurrency slot and the request spacing. The returned
    /// permit must stay alive until the response body has been consumed.
    async fn acquire(&self) -> Option<OwnedSemaphorePermit> {
        let permit = match &self.permits {
            Some(permits) => Some(
                permits
                    .clone()
                    .acquire_owned()
                    .await
                    .expect("semaphore rate limiter tidak pernah ditutup"),
            ),
            None => None,
        };
        let mut next_allowed = self.next_allowed.lock().await;
        let now = Instant::now();
        if *next_allowed > now {
            tokio::time::sleep(*next_allowed - now).await;
        }
        *next_allowed = Instant::now() + self.interval;
        permit
    }
}

pub fn user_agent(_contact_email: &str) -> String {
    USER_AGENT.to_string()
}

/// Response kept together with the source's concurrency permit so an
/// in-flight slot is not released until the body finishes reading.
#[derive(Debug)]
pub struct SourceResponse {
    response: reqwest::Response,
    _permit: Option<OwnedSemaphorePermit>,
}

impl SourceResponse {
    #[allow(dead_code)] // dipakai test dan pemanggil yang memeriksa status
    pub fn status(&self) -> StatusCode {
        self.response.status()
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

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get("retry-after")?.to_str().ok()?.trim();
    value.parse::<u64>().ok().map(Duration::from_secs)
}

fn jitter_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0)
}

/// Exponential backoff with equal jitter: half fixed, half random.
pub fn backoff_delay(base: Duration, attempt: u32) -> Duration {
    let exponential = base.saturating_mul(1u32 << attempt.min(16));
    let total_ms = u128::min(exponential.as_millis(), u64::MAX as u128) as u64;
    if total_ms == 0 {
        return Duration::ZERO;
    }
    let half = total_ms / 2;
    let jitter = jitter_seed() % (total_ms - half + 1);
    Duration::from_millis(half + jitter)
}

/// Send a request through a source's limiter, retrying up to three times on
/// 429/5xx and transport errors. `Retry-After` is honoured on 429; otherwise
/// exponential backoff with jitter is used. Client errors are never retried.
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
    let mut attempt: u32 = 0;
    let mut waited = Duration::ZERO;
    loop {
        let permit = limiter.acquire().await;
        let response = build().send().await;
        match response {
            Ok(response) => {
                let status = response.status();
                if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    if attempt < MAX_RETRIES {
                        let delay = retry_after(response.headers())
                            .unwrap_or_else(|| backoff_delay(retry_delay, attempt));
                        drop(permit);
                        if waited.saturating_add(delay) > max_wait {
                            tracing::warn!(
                                %status,
                                source = label,
                                attempt = attempt + 1,
                                "batas waktu tunggu retry sumber tercapai"
                            );
                            return Err(AppError::External(format!(
                                "{label} HTTP {status} setelah {} percobaan (batas waktu tunggu retry tercapai)",
                                attempt + 1
                            )));
                        }
                        tracing::warn!(
                            %status,
                            source = label,
                            attempt = attempt + 1,
                            delay_ms = delay.as_millis() as u64,
                            "sumber gagal sementara, mencoba ulang"
                        );
                        tokio::time::sleep(delay).await;
                        waited += delay;
                        attempt += 1;
                        continue;
                    }
                    return Err(AppError::External(format!(
                        "{label} HTTP {status} setelah {} percobaan",
                        attempt + 1
                    )));
                }
                if !status.is_success() {
                    return Err(AppError::External(format!("{label} HTTP {status}")));
                }
                return Ok(SourceResponse {
                    response,
                    _permit: permit,
                });
            }
            Err(err) => {
                drop(permit);
                if attempt < MAX_RETRIES {
                    let delay = backoff_delay(retry_delay, attempt);
                    if waited.saturating_add(delay) > max_wait {
                        return Err(AppError::External(format!(
                            "{label} gagal dihubungi: {err} (batas waktu tunggu retry tercapai)"
                        )));
                    }
                    tracing::warn!(
                        source = label,
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis() as u64,
                        error = %err,
                        "gagal menghubungi sumber, mencoba ulang"
                    );
                    tokio::time::sleep(delay).await;
                    waited += delay;
                    attempt += 1;
                    continue;
                }
                return Err(AppError::External(format!(
                    "{label} gagal dihubungi: {err}"
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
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
                let _permit = limiter.acquire().await;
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
        let response = send_with_retry(&limiter, Duration::from_millis(1), "Uji", || {
            http.get(&url)
        })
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

    #[test]
    fn user_agent_has_app_version_and_repo_url() {
        assert!(USER_AGENT.starts_with("CiteSeek/"));
        assert!(USER_AGENT.contains(env!("CARGO_PKG_VERSION")));
        assert!(USER_AGENT.contains("https://github.com/"));
    }

    #[tokio::test]
    async fn retries_transient_status_then_succeeds() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(429))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/x"))
            .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;
        let limiter = RateLimiter::new(Duration::from_millis(0));
        let http = reqwest::Client::new();
        let url = format!("{}/x", server.uri());
        let response = send_with_retry(&limiter, Duration::from_millis(1), "Uji", || {
            http.get(&url)
        })
        .await
        .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn gives_up_after_three_retries_and_skips_client_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/fail"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/bad"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&server)
            .await;
        let limiter = RateLimiter::new(Duration::from_millis(0));
        let http = reqwest::Client::new();
        let fail_url = format!("{}/fail", server.uri());
        let error = send_with_retry(&limiter, Duration::from_millis(1), "Uji", || {
            http.get(&fail_url)
        })
        .await
        .expect_err("harus gagal");
        assert!(matches!(error, AppError::External(_)));
        let bad_url = format!("{}/bad", server.uri());
        let error = send_with_retry(&limiter, Duration::from_millis(1), "Uji", || {
            http.get(&bad_url)
        })
        .await
        .expect_err("harus gagal");
        assert!(matches!(error, AppError::External(_)));
        assert_eq!(server.received_requests().await.unwrap().len(), 5);
    }
}

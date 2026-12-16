// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::time::Duration;

use reqwest::StatusCode;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::errors::AppError;

pub const MAX_RETRIES: u32 = 3;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(500);
pub const USER_AGENT: &str =
    "CiteSeek/1.0 (+https://github.com/gibrandevlab/CITESEEK; gibrandevlab)";

/// Per-source rate limiter; every request to one source waits its turn.
pub struct RateLimiter {
    interval: Duration,
    next_allowed: Mutex<Instant>,
}

impl RateLimiter {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            next_allowed: Mutex::new(Instant::now()),
        }
    }

    pub async fn wait(&self) {
        let mut next_allowed = self.next_allowed.lock().await;
        let now = Instant::now();
        if *next_allowed > now {
            tokio::time::sleep(*next_allowed - now).await;
        }
        *next_allowed = Instant::now() + self.interval;
    }
}

pub fn user_agent(_contact_email: &str) -> String {
    USER_AGENT.to_string()
}

/// Send a request through a source's limiter, retrying up to three times with
/// exponential backoff on 429/5xx. Client errors are never retried.
pub async fn send_with_retry<F>(
    limiter: &RateLimiter,
    retry_delay: Duration,
    label: &str,
    mut build: F,
) -> Result<reqwest::Response, AppError>
where
    F: FnMut() -> reqwest::RequestBuilder,
{
    let mut attempt: u32 = 0;
    loop {
        limiter.wait().await;
        let response = build().send().await;
        match response {
            Ok(response) => {
                let status = response.status();
                if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    if attempt < MAX_RETRIES {
                        let delay = retry_delay * 2u32.saturating_pow(attempt);
                        tracing::warn!(
                            %status,
                            source = label,
                            attempt = attempt + 1,
                            "sumber gagal sementara, mencoba ulang"
                        );
                        tokio::time::sleep(delay).await;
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
                return Ok(response);
            }
            Err(err) => {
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
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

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

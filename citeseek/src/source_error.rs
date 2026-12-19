// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Centralized classification of source errors and retry timing helpers.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use serde::Serialize;

use crate::models::Source;
use crate::source_config::{MAX_BACKOFF, MAX_RETRY_WAIT};

/// Error buckets used for retry decisions, logs, and user notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorKind {
    RateLimited,
    QuotaExhausted,
    AuthRequired,
    KeyInvalid,
    ServerError,
    NetworkOffline,
    BadRequest,
    NotFound,
    ParseError,
    CircuitOpen,
    Cancelled,
    /// Not an error: informational notice (e.g. arXiv's polite 3s delay).
    Info,
}

impl ErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::RateLimited => "RATE_LIMITED",
            ErrorKind::QuotaExhausted => "QUOTA_EXHAUSTED",
            ErrorKind::AuthRequired => "AUTH_REQUIRED",
            ErrorKind::KeyInvalid => "KEY_INVALID",
            ErrorKind::ServerError => "SERVER_ERROR",
            ErrorKind::NetworkOffline => "NETWORK_OFFLINE",
            ErrorKind::BadRequest => "BAD_REQUEST",
            ErrorKind::NotFound => "NOT_FOUND",
            ErrorKind::ParseError => "PARSE_ERROR",
            ErrorKind::CircuitOpen => "CIRCUIT_OPEN",
            ErrorKind::Cancelled => "CANCELLED",
            ErrorKind::Info => "INFO",
        }
    }

    /// Transient failures are retried by `send_with_retry`.
    pub fn is_retryable(self) -> bool {
        matches!(self, ErrorKind::RateLimited | ErrorKind::ServerError)
    }

    /// Network failures must not trip the per-source circuit breaker.
    pub fn counts_for_circuit(self) -> bool {
        !matches!(
            self,
            ErrorKind::NetworkOffline
                | ErrorKind::Cancelled
                | ErrorKind::BadRequest
                | ErrorKind::NotFound
        )
    }

    fn needs_notification(self) -> bool {
        !matches!(
            self,
            ErrorKind::BadRequest
                | ErrorKind::NotFound
                | ErrorKind::ParseError
                | ErrorKind::Cancelled
        )
    }
}

/// Structured error returned by source clients.
#[derive(Debug, Clone)]
pub struct SourceError {
    pub source: Source,
    pub kind: ErrorKind,
    pub status: Option<u16>,
    pub message: String,
    pub retry_after: Option<Duration>,
}

impl SourceError {
    pub fn new(source: Source, kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            source,
            kind,
            status: None,
            message: message.into(),
            retry_after: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_retry_after(mut self, retry_after: Option<Duration>) -> Self {
        self.retry_after = retry_after;
        self
    }

    pub fn should_notify(&self) -> bool {
        self.kind.needs_notification()
    }
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SourceError {}

/// Single classification entry point for HTTP status codes.
///
/// `body` is a short snippet of the response body (used for provider-specific
/// markers such as OpenAlex `key_not_activated` or Europe PMC `errCode`).
pub fn classify_http(source: Source, status: StatusCode, body: &str) -> ErrorKind {
    let lower = body.to_ascii_lowercase();
    match status.as_u16() {
        429 => {
            // OpenAlex uses 429/409 for the daily (budget) limit, not just
            // per-second throttling; stop calling it until the reset.
            if source == Source::OpenAlex {
                ErrorKind::QuotaExhausted
            } else {
                ErrorKind::RateLimited
            }
        }
        409 if source == Source::OpenAlex => ErrorKind::QuotaExhausted,
        401 => ErrorKind::AuthRequired,
        403 => {
            if lower.contains("key_not_activated")
                || (source == Source::OpenAlex
                    && (lower.contains("daily")
                        || lower.contains("quota")
                        || lower.contains("budget")
                        || lower.contains("limit")))
            {
                if source == Source::OpenAlex {
                    ErrorKind::QuotaExhausted
                } else {
                    ErrorKind::KeyInvalid
                }
            } else if lower.contains("api key")
                || lower.contains("api_key")
                || lower.contains("invalid key")
                || lower.contains("unauthorized")
            {
                ErrorKind::KeyInvalid
            } else {
                ErrorKind::AuthRequired
            }
        }
        400 | 422 => ErrorKind::BadRequest,
        404 => ErrorKind::NotFound,
        500..=599 => ErrorKind::ServerError,
        _ => ErrorKind::BadRequest,
    }
}

/// Classify a transport error. Timeouts, DNS failures, and connection errors
/// are treated as offline (not as a source failure).
pub fn classify_transport(error: &reqwest::Error) -> ErrorKind {
    if error.is_timeout() || error.is_connect() || error.is_request() {
        ErrorKind::NetworkOffline
    } else {
        ErrorKind::NetworkOffline
    }
}

/// Parse a `Retry-After` header value: either delta-seconds or an HTTP date.
pub fn parse_retry_after_value(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = httpdate::parse_http_date(value).ok()?;
    match when.duration_since(now) {
        Ok(wait) => Some(wait),
        Err(_) => Some(Duration::ZERO),
    }
}

pub fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get("retry-after")?.to_str().ok()?;
    parse_retry_after_value(value, SystemTime::now())
}

pub fn jitter_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0)
}

/// Exponential backoff with equal jitter (half fixed, half random), capped at
/// [`MAX_BACKOFF`]. Attempt 0 = 1x base, 1 = 2x, 2 = 4x, 3 = 8x.
pub fn backoff_delay(base: Duration, attempt: u32) -> Duration {
    let exponential = base.saturating_mul(1u32 << attempt.min(16));
    let capped = exponential.min(MAX_BACKOFF);
    let total_ms = u128::min(capped.as_millis(), u64::MAX as u128) as u64;
    if total_ms == 0 {
        return Duration::ZERO;
    }
    let half = total_ms / 2;
    let jitter = jitter_seed() % (total_ms - half + 1);
    Duration::from_millis(half + jitter)
}

/// Upper bound a retry wait so one slow source cannot stall the whole search.
pub fn retry_wait_exceeded(waited: Duration, next: Duration) -> bool {
    waited.saturating_add(next) > MAX_RETRY_WAIT
}

/// User-facing notification for a source error. Returns `None` for errors that
/// should only be logged (bad request, not found, parse errors).
pub fn notification_for(
    source: Source,
    kind: ErrorKind,
    has_key: bool,
) -> Option<(&'static str, String)> {
    let name = crate::source_config::source_display_name(source);
    match kind {
        ErrorKind::RateLimited => Some((
            "warning",
            match source {
                Source::SemanticScholar => {
                    "Semantic Scholar sedang sibuk (dipakai banyak orang). Aplikasi mencoba lagi otomatis."
                        .to_string()
                }
                Source::PubMed => format!(
                    "{name} sedang membatasi permintaan. Isi email di Pengaturan agar masuk kebijakan penggunaan NCBI."
                ),
                _ => format!(
                    "{name} sedang membatasi permintaan. Aplikasi mencoba lagi otomatis."
                ),
            },
        )),
        ErrorKind::QuotaExhausted => Some((
            "warning",
            match source {
                Source::OpenAlex if !has_key => {
                    "OpenAlex sudah habis kuota harian tanpa API key. Buat key gratis di openalex.org lalu tempel di Pengaturan."
                        .to_string()
                }
                Source::OpenAlex => {
                    "OpenAlex sudah mencapai batas kuota. Panggilan ke OpenAlex dihentikan sampai kuota reset."
                        .to_string()
                }
                _ => format!(
                    "{name} sudah mencapai batas kuota. Sumber ini dihentikan sementara."
                ),
            },
        )),
        ErrorKind::AuthRequired | ErrorKind::KeyInvalid => Some((
            "warning",
            format!(
                "{name} menolak permintaan (autentikasi/API key). Periksa API key di Pengaturan bila Anda memakainya."
            ),
        )),
        ErrorKind::ServerError => Some((
            "warning",
            format!("{name} sedang bermasalah di sisi server. Aplikasi mencoba lagi otomatis."),
        )),
        ErrorKind::NetworkOffline => Some((
            "warning",
            "Tidak ada koneksi internet. Hasil dari cache tetap tersedia.".to_string(),
        )),
        ErrorKind::CircuitOpen => Some((
            "error",
            format!(
                "{name} dihentikan sementara setelah beberapa kegagalan berturut-turut. Sumber lain tetap dipakai."
            ),
        )),
        ErrorKind::BadRequest | ErrorKind::NotFound | ErrorKind::ParseError | ErrorKind::Cancelled => {
            None
        }
        ErrorKind::Info => Some((
            "info",
            match source {
                Source::Arxiv => {
                    "Mengambil data dari arXiv dengan jeda 3 detik per request sesuai aturan mereka."
                        .to_string()
                }
                _ => format!("{name}: mengambil data..."),
            },
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn classifies_status_codes_per_source() {
        assert_eq!(
            classify_http(Source::SemanticScholar, StatusCode::TOO_MANY_REQUESTS, ""),
            ErrorKind::RateLimited
        );
        assert_eq!(
            classify_http(Source::OpenAlex, StatusCode::TOO_MANY_REQUESTS, ""),
            ErrorKind::QuotaExhausted
        );
        assert_eq!(
            classify_http(Source::OpenAlex, StatusCode::CONFLICT, ""),
            ErrorKind::QuotaExhausted
        );
        assert_eq!(
            classify_http(
                Source::OpenAlex,
                StatusCode::FORBIDDEN,
                r#"{"error":"key_not_activated"}"#
            ),
            ErrorKind::QuotaExhausted
        );
        assert_eq!(
            classify_http(Source::SemanticScholar, StatusCode::UNAUTHORIZED, ""),
            ErrorKind::AuthRequired
        );
        assert_eq!(
            classify_http(Source::PubMed, StatusCode::FORBIDDEN, "API key invalid"),
            ErrorKind::KeyInvalid
        );
        assert_eq!(
            classify_http(Source::Doaj, StatusCode::NOT_FOUND, ""),
            ErrorKind::NotFound
        );
        assert_eq!(
            classify_http(Source::Crossref, StatusCode::BAD_REQUEST, ""),
            ErrorKind::BadRequest
        );
        assert_eq!(
            classify_http(Source::Arxiv, StatusCode::SERVICE_UNAVAILABLE, ""),
            ErrorKind::ServerError
        );
    }

    #[test]
    fn retryable_kinds_match_policy() {
        assert!(ErrorKind::RateLimited.is_retryable());
        assert!(ErrorKind::ServerError.is_retryable());
        assert!(!ErrorKind::BadRequest.is_retryable());
        assert!(!ErrorKind::NotFound.is_retryable());
        assert!(!ErrorKind::AuthRequired.is_retryable());
        assert!(!ErrorKind::KeyInvalid.is_retryable());
        assert!(!ErrorKind::NetworkOffline.counts_for_circuit());
        assert!(ErrorKind::ServerError.counts_for_circuit());
    }

    #[test]
    fn parses_retry_after_seconds_and_http_date() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(
            parse_retry_after_value("120", now),
            Some(Duration::from_secs(120))
        );
        // 2023-11-14 22:13:20 UTC + 42 seconds
        let future = "Tue, 14 Nov 2023 22:14:02 GMT";
        assert_eq!(
            parse_retry_after_value(future, now),
            Some(Duration::from_secs(42))
        );
        // Past HTTP dates are clamped to zero instead of underflowing.
        let past = "Tue, 14 Nov 2023 22:12:00 GMT";
        assert_eq!(parse_retry_after_value(past, now), Some(Duration::ZERO));
        assert_eq!(parse_retry_after_value("bukan angka", now), None);
        assert_eq!(parse_retry_after_value("   ", now), None);
    }

    #[test]
    fn backoff_doubles_and_caps_after_jitter() {
        let base = Duration::from_secs(1);
        for attempt in 0..8u32 {
            let delay = backoff_delay(base, attempt);
            let expected = (base * (1u32 << attempt)).min(MAX_BACKOFF);
            assert!(
                delay <= expected,
                "attempt {attempt}: {delay:?} > {expected:?}"
            );
            assert!(
                delay >= expected / 2,
                "attempt {attempt}: {delay:?} < half of {expected:?}"
            );
        }
        assert_eq!(backoff_delay(Duration::ZERO, 0), Duration::ZERO);
    }

    #[test]
    fn retry_wait_budget_stops_large_waits() {
        assert!(!retry_wait_exceeded(
            Duration::from_secs(2),
            Duration::from_secs(3)
        ));
        assert!(retry_wait_exceeded(
            Duration::from_secs(9),
            Duration::from_secs(2)
        ));
    }

    #[test]
    fn notifications_explain_quota_and_offline_cases() {
        let (severity, message) =
            notification_for(Source::OpenAlex, ErrorKind::QuotaExhausted, false).unwrap();
        assert_eq!(severity, "warning");
        assert!(message.contains("openalex.org"));
        assert!(message.contains("Pengaturan"));
        let (_, offline) =
            notification_for(Source::SemanticScholar, ErrorKind::NetworkOffline, false).unwrap();
        assert!(offline.contains("cache"));
        assert!(notification_for(Source::Doaj, ErrorKind::ParseError, false).is_none());
    }
}

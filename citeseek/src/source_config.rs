// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Single place to tune rate limits and paging limits for every metadata source.
//! Change numbers here; the limiter/retry logic in `source_http.rs` reads them.
//!
//! All defaults are deliberately below the official limits so one desktop
//! install does not trip provider bans.
#![allow(dead_code)] // Config constants are documented defaults even when unused yet.
use std::time::Duration;

use crate::models::Source;

/// Human-readable source name used in logs and notifications.
pub fn source_display_name(source: Source) -> &'static str {
    match source {
        Source::OpenAlex => "OpenAlex",
        Source::Crossref => "Crossref",
        Source::SemanticScholar => "Semantic Scholar",
        Source::Arxiv => "arXiv",
        Source::PubMed => "PubMed",
        Source::EuropePmc => "Europe PMC",
        Source::Doaj => "DOAJ",
        Source::JurnalBsi => "UBSI e-Journal",
        Source::Upload => "Unggahan",
    }
}

/// Default minimum gap between two requests to the same source.
pub const OPENALEX_MIN_INTERVAL_NO_KEY: Duration = Duration::from_millis(200);
/// Free key allows roughly 5 req/s (official limit is 30 req/s).
pub const OPENALEX_MIN_INTERVAL_WITH_KEY: Duration = Duration::from_millis(200);
pub const OPENALEX_MAX_IN_FLIGHT_NO_KEY: usize = 1;
pub const OPENALEX_MAX_IN_FLIGHT_WITH_KEY: usize = 2;
pub const OPENALEX_PER_PAGE_MAX: usize = 100;
/// OpenAlex basic paging stops at 10,000 results; cursor paging needs a key.
pub const OPENALEX_BASIC_PAGING_MAX_RESULTS: usize = 10_000;
pub const OPENALEX_MAX_RESULTS_PER_QUERY: usize = 10_000;

/// Crossref public pool (no mailto): 5 req/s for DOI lookup, 1 req/s for query.
pub const CROSSREF_PUBLIC_DOI_INTERVAL: Duration = Duration::from_millis(200);
pub const CROSSREF_PUBLIC_QUERY_INTERVAL: Duration = Duration::from_secs(1);
pub const CROSSREF_PUBLIC_MAX_IN_FLIGHT: usize = 1;
/// Crossref polite pool (mailto set): 10 req/s DOI, 3 req/s query.
pub const CROSSREF_POLITE_DOI_INTERVAL: Duration = Duration::from_millis(100);
pub const CROSSREF_POLITE_QUERY_INTERVAL: Duration = Duration::from_millis(334);
pub const CROSSREF_POLITE_MAX_IN_FLIGHT: usize = 3;

/// Semantic Scholar: never faster than 1 req/s, key or no key.
pub const SEMANTIC_SCHOLAR_MIN_INTERVAL: Duration = Duration::from_secs(1);
pub const SEMANTIC_SCHOLAR_MAX_IN_FLIGHT: usize = 1;

/// arXiv: 1 request per 3 seconds, one connection at a time, no burst.
pub const ARXIV_MIN_INTERVAL: Duration = Duration::from_secs(3);
pub const ARXIV_MAX_IN_FLIGHT: usize = 1;
pub const ARXIV_MAX_RESULTS_PER_QUERY: usize = 30_000;
/// Atom feed page size (arXiv recommends at most 2,000 per request).
pub const ARXIV_MAX_PAGE_SIZE: usize = 2_000;

/// NCBI E-utilities: 3 req/s without key (use ~2.5), 10 req/s with key.
pub const PUBMED_MIN_INTERVAL_NO_KEY: Duration = Duration::from_millis(400);
pub const PUBMED_MIN_INTERVAL_WITH_KEY: Duration = Duration::from_millis(100);
pub const PUBMED_MAX_IN_FLIGHT: usize = 1;

/// Europe PMC: 10 req/s or 500 req/minute; use ~5 req/s and also enforce the
/// per-minute window.
pub const EUROPE_PMC_MIN_INTERVAL: Duration = Duration::from_millis(200);
pub const EUROPE_PMC_MAX_IN_FLIGHT: usize = 2;
pub const EUROPE_PMC_WINDOW_LIMIT: usize = 500;
pub const EUROPE_PMC_WINDOW: Duration = Duration::from_secs(60);
/// Europe PMC caps `pageSize` at 1000.
pub const EUROPE_PMC_PAGE_SIZE_MAX: usize = 1_000;

/// DOAJ: 2 req/s with bursts up to 5; we use ~1.5 req/s.
pub const DOAJ_MIN_INTERVAL: Duration = Duration::from_millis(667);
pub const DOAJ_BURST: usize = 5;
pub const DOAJ_MAX_IN_FLIGHT: usize = 1;
/// DOAJ pageSize limit confirmed in the swagger of https://doaj.org/api/swagger.json.
pub const DOAJ_PAGE_SIZE_MAX: usize = 50;
/// DOAJ search is shallow; stop after roughly 1,000 records per query.
pub const DOAJ_MAX_RESULTS_PER_QUERY: usize = 1_000;

/// Retry/backoff policy shared by every source.
pub const MAX_RETRIES: u32 = 3; // 4 attempts total
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Base delay for the 1s, 2s, 4s, 8s exponential backoff.
pub const DEFAULT_RETRY_DELAY: Duration = Duration::from_secs(1);
pub const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Batas total jeda retry per panggilan sumber.
pub const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);
/// Circuit breaker: consecutive failures before opening.
pub const CIRCUIT_BREAKER_THRESHOLD: u32 = 5;
pub const CIRCUIT_BREAKER_COOLDOWN: Duration = Duration::from_secs(300);
/// Successes required before slowly raising the rate after a 429.
pub const RATE_RECOVERY_SUCCESSES: u32 = 5;

/// Limits for one limiter instance.
#[derive(Debug, Clone, Copy)]
pub struct LimiterConfig {
    pub min_interval: Duration,
    pub max_interval: Duration,
    pub max_in_flight: usize,
    /// Token-bucket capacity (1 = strict spacing, >1 = short burst allowed).
    pub burst: usize,
    /// Optional sliding window, e.g. Europe PMC's 500 requests / 60 seconds.
    pub window: Option<(usize, Duration)>,
}

impl LimiterConfig {
    pub const fn new(
        min_interval: Duration,
        max_in_flight: usize,
        burst: usize,
        window: Option<(usize, Duration)>,
    ) -> Self {
        Self {
            min_interval,
            max_interval: Duration::from_secs(60),
            max_in_flight,
            burst: if burst == 0 { 1 } else { burst },
            window,
        }
    }
}

/// Crossref has two independent queues: DOI lookup and query/filter search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimiterRole {
    Primary,
    CrossrefDoi,
    CrossrefQuery,
    SemanticScholar,
}

/// Pick the limiter settings for a source.
///
/// `has_key` refers to the source's optional API key, `polite` is used by
/// Crossref (true when the user filled CONTACT_EMAIL).
pub fn limiter_config(
    source: Source,
    role: LimiterRole,
    has_key: bool,
    polite: bool,
    semantic_scholar_interval: Option<Duration>,
) -> LimiterConfig {
    match (source, role) {
        (Source::OpenAlex, _) => {
            if has_key {
                LimiterConfig::new(OPENALEX_MIN_INTERVAL_WITH_KEY, 2, 1, None)
                    .with_max_in_flight(OPENALEX_MAX_IN_FLIGHT_WITH_KEY)
            } else {
                LimiterConfig::new(OPENALEX_MIN_INTERVAL_NO_KEY, 1, 1, None)
                    .with_max_in_flight(OPENALEX_MAX_IN_FLIGHT_NO_KEY)
            }
        }
        (Source::Crossref, LimiterRole::CrossrefDoi) => {
            if polite {
                LimiterConfig::new(
                    CROSSREF_POLITE_DOI_INTERVAL,
                    CROSSREF_POLITE_MAX_IN_FLIGHT,
                    1,
                    None,
                )
            } else {
                LimiterConfig::new(
                    CROSSREF_PUBLIC_DOI_INTERVAL,
                    CROSSREF_PUBLIC_MAX_IN_FLIGHT,
                    1,
                    None,
                )
            }
        }
        (Source::Crossref, _) => {
            if polite {
                LimiterConfig::new(
                    CROSSREF_POLITE_QUERY_INTERVAL,
                    CROSSREF_POLITE_MAX_IN_FLIGHT,
                    1,
                    None,
                )
            } else {
                LimiterConfig::new(
                    CROSSREF_PUBLIC_QUERY_INTERVAL,
                    CROSSREF_PUBLIC_MAX_IN_FLIGHT,
                    1,
                    None,
                )
            }
        }
        (Source::SemanticScholar, _) => {
            // The hard floor is 1 req/s; a user with a higher-tier key may
            // manually set a shorter interval in Settings.
            let interval = semantic_scholar_interval.filter(|value| {
                *value >= Duration::from_millis(100) && *value <= SEMANTIC_SCHOLAR_MIN_INTERVAL
            });
            LimiterConfig::new(
                interval.unwrap_or(SEMANTIC_SCHOLAR_MIN_INTERVAL),
                SEMANTIC_SCHOLAR_MAX_IN_FLIGHT,
                1,
                None,
            )
        }
        (Source::Arxiv, _) => LimiterConfig::new(ARXIV_MIN_INTERVAL, ARXIV_MAX_IN_FLIGHT, 1, None),
        (Source::PubMed, _) => {
            if has_key {
                LimiterConfig::new(PUBMED_MIN_INTERVAL_WITH_KEY, PUBMED_MAX_IN_FLIGHT, 1, None)
            } else {
                LimiterConfig::new(PUBMED_MIN_INTERVAL_NO_KEY, PUBMED_MAX_IN_FLIGHT, 1, None)
            }
        }
        (Source::EuropePmc, _) => LimiterConfig::new(
            EUROPE_PMC_MIN_INTERVAL,
            EUROPE_PMC_MAX_IN_FLIGHT,
            1,
            Some((EUROPE_PMC_WINDOW_LIMIT, EUROPE_PMC_WINDOW)),
        ),
        (Source::Doaj, _) => {
            LimiterConfig::new(DOAJ_MIN_INTERVAL, DOAJ_MAX_IN_FLIGHT, DOAJ_BURST, None)
        }
        (Source::JurnalBsi, _) => LimiterConfig::new(Duration::from_millis(500), 1, 1, None),
        (Source::Upload, _) => LimiterConfig::new(Duration::from_secs(1), 1, 1, None),
    }
}

impl LimiterConfig {
    pub const fn with_max_in_flight(mut self, value: usize) -> Self {
        self.max_in_flight = if value == 0 { 1 } else { value };
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_verified_provider_limits() {
        let oa = limiter_config(Source::OpenAlex, LimiterRole::Primary, false, false, None);
        assert_eq!(oa.min_interval, Duration::from_millis(200));
        assert_eq!(oa.max_in_flight, 1);

        let s2_key = limiter_config(
            Source::SemanticScholar,
            LimiterRole::SemanticScholar,
            true,
            false,
            None,
        );
        assert_eq!(s2_key.min_interval, Duration::from_secs(1));

        let arxiv = limiter_config(Source::Arxiv, LimiterRole::Primary, false, false, None);
        assert_eq!(arxiv.min_interval, Duration::from_secs(3));
        assert_eq!(arxiv.burst, 1);

        let doaj = limiter_config(Source::Doaj, LimiterRole::Primary, false, false, None);
        assert_eq!(doaj.burst, DOAJ_BURST);
        assert_eq!(DOAJ_PAGE_SIZE_MAX, 50);

        let public_query = limiter_config(
            Source::Crossref,
            LimiterRole::CrossrefQuery,
            false,
            false,
            None,
        );
        assert_eq!(public_query.min_interval, Duration::from_secs(1));
        let polite_query = limiter_config(
            Source::Crossref,
            LimiterRole::CrossrefQuery,
            false,
            true,
            None,
        );
        assert_eq!(polite_query.min_interval, Duration::from_millis(334));
        assert_eq!(polite_query.max_in_flight, 3);
    }

    #[test]
    fn semantic_scholar_manual_interval_cannot_go_below_100ms_or_above_1s() {
        let faster = limiter_config(
            Source::SemanticScholar,
            LimiterRole::SemanticScholar,
            true,
            false,
            Some(Duration::from_millis(200)),
        );
        assert_eq!(faster.min_interval, Duration::from_millis(200));
        let too_slow = limiter_config(
            Source::SemanticScholar,
            LimiterRole::SemanticScholar,
            true,
            false,
            Some(Duration::from_secs(5)),
        );
        assert_eq!(too_slow.min_interval, Duration::from_secs(1));
    }
}

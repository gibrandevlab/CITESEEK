// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Wired into the search endpoint in a later milestone.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{LimiterRole, OPENALEX_PER_PAGE_MAX, limiter_config};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, SourceResponse, send_with_retry, user_agent,
};
use crate::source_settings::SourceRuntime;

const OPENALEX_SELECT: &str = "id,doi,title,publication_year,authorships,primary_location,best_oa_location,abstract_inverted_index,cited_by_count,type";
const OPENALEX_FILTER: &str = "type:article|preprint";

#[derive(Debug, Deserialize)]
struct OpenAlexResponse {
    #[serde(default)]
    results: Vec<OpenAlexWork>,
}

#[derive(Debug, Deserialize)]
struct OpenAlexWork {
    id: Option<String>,
    doi: Option<String>,
    title: Option<String>,
    publication_year: Option<i32>,
    #[serde(default)]
    authorships: Vec<Authorship>,
    primary_location: Option<Location>,
    best_oa_location: Option<Location>,
    abstract_inverted_index: Option<HashMap<String, Vec<usize>>>,
    cited_by_count: Option<u32>,
    #[serde(rename = "type")]
    work_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Authorship {
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
struct Author {
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Location {
    source: Option<LocationSource>,
    pdf_url: Option<String>,
    landing_page_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LocationSource {
    display_name: Option<String>,
}

/// Rebuild the abstract from OpenAlex's word -> positions inverted index.
pub fn rebuild_abstract(index: &HashMap<String, Vec<usize>>) -> Option<String> {
    let mut words: Vec<(usize, &str)> = index
        .iter()
        .flat_map(|(word, positions)| positions.iter().map(move |pos| (*pos, word.as_str())))
        .collect();
    words.sort_by_key(|(pos, _)| *pos);
    let text = words
        .iter()
        .map(|(_, word)| *word)
        .collect::<Vec<_>>()
        .join(" ");
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

fn normalize_work(work: OpenAlexWork) -> Paper {
    let primary = work.primary_location.as_ref();
    let journal = non_empty(
        primary
            .and_then(|location| location.source.as_ref())
            .and_then(|source| source.source_name())
            .map(str::to_string),
    );
    let landing_page = non_empty(primary.and_then(|location| location.landing_page_url.clone()));
    let pdf_url = non_empty(
        work.best_oa_location
            .as_ref()
            .and_then(|location| location.pdf_url.clone()),
    );
    let abstract_text = work
        .abstract_inverted_index
        .as_ref()
        .and_then(rebuild_abstract)
        .and_then(|text| non_empty(Some(text)));
    let authors = work
        .authorships
        .into_iter()
        .filter_map(|authorship| authorship.author)
        .filter_map(|author| non_empty(author.display_name))
        .collect::<Vec<_>>();
    let title = non_empty(work.title).unwrap_or_default();
    let doi = work.doi.as_deref().and_then(normalize_doi);
    let is_preprint = work
        .work_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("preprint"));
    let id = non_empty(work.id);

    Paper {
        url: landing_page.or_else(|| id.clone()),
        id,
        title,
        authors,
        journal,
        year: work.publication_year,
        doi,
        abstract_text,
        pdf_url,
        source: Source::OpenAlex,
        cited_by_count: work.cited_by_count,
        is_preprint,
        abstract_only: false,
        file_hash: None,
        pdf_rel_path: None,
        language: None,
        similarity: None,
    }
}

impl LocationSource {
    fn source_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }
}

/// Client for the OpenAlex works endpoint with a per-source rate limiter,
/// timeout, and bounded retries on 429/5xx.
#[derive(Clone)]
pub struct OpenAlexClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
    runtime: Option<Arc<SourceRuntime>>,
}

impl OpenAlexClient {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        contact_email: &str,
    ) -> Result<Self, AppError> {
        let user_agent = user_agent(contact_email);
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(user_agent)
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        let api_key = api_key.into();
        let has_key = !api_key.trim().is_empty();
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            rate_limiter: Arc::new(RateLimiter::for_source(
                Source::OpenAlex,
                limiter_config(Source::OpenAlex, LimiterRole::Primary, has_key, false, None),
                has_key,
            )),
            retry_delay: DEFAULT_RETRY_DELAY,
            runtime: None,
        })
    }

    /// Attach the shared runtime settings so key changes in Settings take
    /// effect without restarting the app.
    pub fn with_runtime(mut self, runtime: Arc<SourceRuntime>) -> Self {
        self.runtime = Some(runtime);
        self.refresh_limits();
        self
    }

    pub fn refresh_limits(&self) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let has_key = runtime.snapshot().has_key(Source::OpenAlex);
        self.rate_limiter.reconfigure(
            limiter_config(Source::OpenAlex, LimiterRole::Primary, has_key, false, None),
            has_key,
        );
    }

    fn current_key(&self) -> String {
        match &self.runtime {
            Some(runtime) => runtime.snapshot().openalex_api_key.trim().to_string(),
            None => self.api_key.trim().to_string(),
        }
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.rate_limiter = Arc::new(RateLimiter::new(interval));
        self
    }

    pub async fn search(&self, query: &str, per_page: usize) -> Result<Vec<Paper>, AppError> {
        self.search_with_category(query, per_page, None).await
    }

    pub async fn search_with_category(
        &self,
        query: &str,
        per_page: usize,
        category: Option<&str>,
    ) -> Result<Vec<Paper>, AppError> {
        let api_key = self.current_key();
        if !api_key.is_empty() && self.runtime.is_some() {
            self.check_rate_limit(&api_key).await;
        }
        let filter = match category.map(str::trim).filter(|s| !s.is_empty()) {
            Some("article") => "type:article",
            Some("preprint") => "type:preprint",
            Some("book") => "type:book",
            Some("book-chapter") => "type:book-chapter",
            Some("proceedings-article") => "type:proceedings-article",
            Some("dissertation") => "type:dissertation",
            Some("report") => "type:report",
            Some("dataset") => "type:dataset",
            _ => OPENALEX_FILTER,
        };
        let mut params: Vec<(&str, String)> = vec![
            ("search", query.to_string()),
            ("filter", filter.to_string()),
            ("per-page", per_page.min(OPENALEX_PER_PAGE_MAX).to_string()),
            ("select", OPENALEX_SELECT.to_string()),
        ];
        if !api_key.is_empty() {
            params.push(("api_key", api_key));
        }

        let url = format!("{}/works", self.base_url);
        let response = self.get_with_retry(&url, &params).await?;
        let parsed = response
            .json::<OpenAlexResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("OpenAlex JSON: {err}")))?;
        Ok(parsed.results.into_iter().map(normalize_work).collect())
    }

    /// With an API key, read `/rate-limit` and stop before spending more when
    /// the daily budget is already gone. Any unexpected response shape is
    /// ignored so this check never breaks a search by itself.
    async fn check_rate_limit(&self, api_key: &str) {
        let url = format!("{}/rate-limit", self.base_url);
        let response =
            match send_with_retry(&self.rate_limiter, self.retry_delay, "OpenAlex", || {
                self.http
                    .get(&url)
                    .query(&[("api_key", api_key)])
                    .header("Authorization", format!("Bearer {api_key}"))
            })
            .await
            {
                Ok(response) => response,
                Err(_) => return,
            };
        let Ok(value) = response.json::<serde_json::Value>().await else {
            return;
        };
        let remaining = [
            "daily_remaining_usd",
            "remaining_usd",
            "remaining",
            "budget_remaining",
        ]
        .iter()
        .find_map(|key| value.get(*key).and_then(serde_json::Value::as_f64));
        if remaining.is_some_and(|value| value <= 0.0) {
            let until = value
                .get("reset")
                .or_else(|| value.get("resets_at"))
                .and_then(serde_json::Value::as_str)
                .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
                .map(|when| {
                    let seconds = when
                        .signed_duration_since(chrono::Utc::now())
                        .to_std()
                        .unwrap_or_default();
                    tokio::time::Instant::now() + seconds
                })
                .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(60 * 60 * 12));
            self.rate_limiter.block_until(until).await;
            let message = "OpenAlex sudah mencapai batas kuota harian. Panggilan dihentikan sampai kuota reset.";
            crate::source_log::push_notice(
                Source::OpenAlex,
                crate::source_error::ErrorKind::QuotaExhausted,
                "warning",
                message,
            );
        }
    }

    async fn get_with_retry(
        &self,
        url: &str,
        params: &[(&str, String)],
    ) -> Result<SourceResponse, AppError> {
        send_with_retry(&self.rate_limiter, self.retry_delay, "OpenAlex", || {
            self.http.get(url).query(params)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn rebuild_abstract_orders_words_by_position() {
        let mut index = HashMap::new();
        index.insert("world".to_string(), vec![1]);
        index.insert("hello".to_string(), vec![0]);
        index.insert("again".to_string(), vec![2]);
        assert_eq!(
            rebuild_abstract(&index).as_deref(),
            Some("hello world again")
        );
    }

    #[test]
    fn rebuild_abstract_returns_none_for_empty_index() {
        assert_eq!(rebuild_abstract(&HashMap::new()), None);
    }

    #[test]
    fn normalize_work_maps_openalex_fields() {
        let work: OpenAlexWork = serde_json::from_value(json!({
            "id": "https://openalex.org/W1",
            "doi": "https://doi.org/10.1000/ABC",
            "title": "  A Study  ",
            "publication_year": 2024,
            "authorships": [
                {"author": {"display_name": "Ana"}},
                {"author": {"display_name": "   "}}
            ],
            "primary_location": {
                "source": {"display_name": "Journal of Tests"},
                "landing_page_url": "https://example.org/landing"
            },
            "best_oa_location": {"pdf_url": "https://example.org/paper.pdf"},
            "abstract_inverted_index": {"Abstract": [0], "text": [1]},
            "cited_by_count": 12,
            "type": "article"
        }))
        .expect("valid work fixture");
        let paper = normalize_work(work);
        assert_eq!(paper.title, "A Study");
        assert_eq!(paper.doi.as_deref(), Some("10.1000/abc"));
        assert_eq!(paper.authors, vec!["Ana".to_string()]);
        assert_eq!(paper.journal.as_deref(), Some("Journal of Tests"));
        assert_eq!(paper.year, Some(2024));
        assert_eq!(paper.abstract_text.as_deref(), Some("Abstract text"));
        assert_eq!(
            paper.pdf_url.as_deref(),
            Some("https://example.org/paper.pdf")
        );
        assert_eq!(paper.url.as_deref(), Some("https://example.org/landing"));
        assert_eq!(paper.cited_by_count, Some(12));
        assert!(!paper.is_preprint);
        assert_eq!(paper.source, Source::OpenAlex);
    }

    #[test]
    fn normalize_work_handles_missing_and_preprint_fields() {
        let work: OpenAlexWork = serde_json::from_value(json!({
            "id": "https://openalex.org/W2",
            "type": "preprint",
            "title": null,
            "doi": null,
            "publication_year": null,
            "authorships": [],
            "primary_location": null,
            "best_oa_location": null,
            "abstract_inverted_index": null,
            "cited_by_count": null
        }))
        .expect("valid minimal work fixture");
        let paper = normalize_work(work);
        assert!(paper.title.is_empty());
        assert!(paper.authors.is_empty());
        assert_eq!(paper.journal, None);
        assert_eq!(paper.doi, None);
        assert_eq!(paper.year, None);
        assert_eq!(paper.abstract_text, None);
        assert_eq!(paper.pdf_url, None);
        assert!(paper.is_preprint);
    }

    #[tokio::test]
    async fn search_sends_params_and_maps_results() {
        let server = MockServer::start().await;
        let payload = json!({
            "meta": {"count": 1},
            "results": [{
                "id": "https://openalex.org/W1",
                "doi": "https://doi.org/10.1/ABC",
                "title": "Paper One",
                "publication_year": 2023,
                "authorships": [{"author": {"display_name": "Ana"}}],
                "primary_location": {"source": {"display_name": "J Test"}},
                "best_oa_location": {"pdf_url": "https://example.org/p.pdf"},
                "abstract_inverted_index": {"Hi": [0]},
                "cited_by_count": 3,
                "type": "article"
            }]
        });
        Mock::given(method("GET"))
            .and(path("/works"))
            .and(query_param("search", "caffeine memory"))
            .and(query_param("filter", "type:article|preprint"))
            .and(query_param("per-page", "10"))
            .and(query_param("api_key", "key-123"))
            .and(header("user-agent", crate::source_http::USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_json(payload))
            .mount(&server)
            .await;

        let client = OpenAlexClient::new(server.uri(), "key-123", "test@example.org")
            .expect("client builds")
            .with_min_interval(Duration::from_millis(0));
        let papers = client
            .search("caffeine memory", 10)
            .await
            .expect("search succeeds");
        assert_eq!(papers.len(), 1);
        assert_eq!(papers[0].title, "Paper One");
        assert_eq!(papers[0].doi.as_deref(), Some("10.1/abc"));
    }

    #[tokio::test]
    async fn search_retries_transient_status_then_succeeds() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(429))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
            .mount(&server)
            .await;

        let client = OpenAlexClient::new(server.uri(), "", "test@example.org")
            .expect("client builds")
            .with_retry_delay(Duration::from_millis(1))
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("q", 10).await.expect("search succeeds");
        assert!(papers.is_empty());
        let requests = server.received_requests().await.expect("requests captured");
        assert_eq!(requests.len(), 3);
        assert!(!requests[0].url.query_pairs().any(|(k, _)| k == "api_key"));
    }

    #[tokio::test]
    async fn search_gives_up_after_three_retries() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let client = OpenAlexClient::new(server.uri(), "", "test@example.org")
            .expect("client builds")
            .with_retry_delay(Duration::from_millis(1))
            .with_min_interval(Duration::from_millis(0));
        let error = client.search("q", 10).await.expect_err("search fails");
        assert!(matches!(error, AppError::Source(_)));
        let requests = server.received_requests().await.expect("requests captured");
        assert_eq!(requests.len(), 4);
    }

    #[tokio::test]
    async fn search_does_not_retry_client_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(400))
            .mount(&server)
            .await;

        let client = OpenAlexClient::new(server.uri(), "", "test@example.org")
            .expect("client builds")
            .with_min_interval(Duration::from_millis(0));
        let error = client.search("q", 10).await.expect_err("search fails");
        assert!(matches!(error, AppError::Source(_)));
        let requests = server.received_requests().await.expect("requests captured");
        assert_eq!(requests.len(), 1);
    }
}

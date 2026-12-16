// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Wired into the search endpoint in a later milestone.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;

const OPENALEX_SELECT: &str = "id,doi,title,publication_year,authorships,primary_location,best_oa_location,abstract_inverted_index,cited_by_count,type";
const OPENALEX_FILTER: &str = "type:article|preprint";
const MAX_RETRIES: u32 = 3;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(500);
const DEFAULT_MIN_INTERVAL: Duration = Duration::from_millis(100);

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
        if trimmed.is_empty() { None } else { Some(trimmed) }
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
    let landing_page = non_empty(
        primary
            .and_then(|location| location.landing_page_url.clone()),
    );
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

struct RateLimiter {
    interval: Duration,
    next_allowed: Mutex<Instant>,
}

impl RateLimiter {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            next_allowed: Mutex::new(Instant::now()),
        }
    }

    async fn wait(&self) {
        let mut next_allowed = self.next_allowed.lock().await;
        let now = Instant::now();
        if *next_allowed > now {
            tokio::time::sleep(*next_allowed - now).await;
        }
        *next_allowed = Instant::now() + self.interval;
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
}

impl OpenAlexClient {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        contact_email: &str,
    ) -> Result<Self, AppError> {
        let user_agent = crate::source_http::user_agent(contact_email);
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(user_agent)
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            rate_limiter: Arc::new(RateLimiter::new(DEFAULT_MIN_INTERVAL)),
            retry_delay: DEFAULT_RETRY_DELAY,
        })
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
        let mut params: Vec<(&str, String)> = vec![
            ("search", query.to_string()),
            ("filter", OPENALEX_FILTER.to_string()),
            ("per-page", per_page.to_string()),
            ("select", OPENALEX_SELECT.to_string()),
        ];
        if !self.api_key.trim().is_empty() {
            params.push(("api_key", self.api_key.clone()));
        }

        let url = format!("{}/works", self.base_url);
        let response = self.get_with_retry(&url, &params).await?;
        let parsed = response
            .json::<OpenAlexResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("OpenAlex JSON: {err}")))?;
        Ok(parsed
            .results
            .into_iter()
            .map(normalize_work)
            .collect())
    }

    async fn get_with_retry(
        &self,
        url: &str,
        params: &[(&str, String)],
    ) -> Result<reqwest::Response, AppError> {
        let mut attempt: u32 = 0;
        loop {
            self.rate_limiter.wait().await;
            let response = self.http.get(url).query(params).send().await;
            match response {
                Ok(response) => {
                    let status = response.status();
                    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                        if attempt < MAX_RETRIES {
                            let delay = self.retry_delay * 2u32.saturating_pow(attempt);
                            tracing::warn!(
                                %status,
                                attempt = attempt + 1,
                                "OpenAlex gagal sementara, mencoba ulang"
                            );
                            tokio::time::sleep(delay).await;
                            attempt += 1;
                            continue;
                        }
                        return Err(AppError::External(format!(
                            "OpenAlex HTTP {status} setelah {} percobaan",
                            attempt + 1
                        )));
                    }
                    if !status.is_success() {
                        return Err(AppError::External(format!("OpenAlex HTTP {status}")));
                    }
                    return Ok(response);
                }
                Err(err) => {
                    return Err(AppError::External(format!("OpenAlex gagal dihubungi: {err}")));
                }
            }
        }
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
        assert_eq!(
            paper.abstract_text.as_deref(),
            Some("Abstract text")
        );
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
            .and(header(
                "user-agent",
                "CiteSeek/1.0 (+https://github.com/gibrandevlab/CITESEEK; gibrandevlab)",
            ))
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
        assert!(matches!(error, AppError::External(_)));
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
        assert!(matches!(error, AppError::External(_)));
        let requests = server.received_requests().await.expect("requests captured");
        assert_eq!(requests.len(), 1);
    }
}

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{LimiterRole, limiter_config};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, send_with_retry, user_agent,
};
use crate::source_settings::SourceRuntime;

const FIELDS: &str =
    "title,abstract,year,venue,authors,externalIds,openAccessPdf,citationCount,url,tldr";

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<S2Paper>,
}

#[derive(Debug, Deserialize)]
struct S2Paper {
    #[serde(rename = "paperId")]
    paper_id: Option<String>,
    title: Option<String>,
    #[serde(rename = "abstract")]
    abstract_text: Option<String>,
    year: Option<i32>,
    venue: Option<String>,
    #[serde(default)]
    authors: Vec<S2Author>,
    #[serde(rename = "externalIds")]
    external_ids: Option<S2ExternalIds>,
    #[serde(rename = "openAccessPdf")]
    open_access_pdf: Option<S2Pdf>,
    #[serde(rename = "citationCount")]
    citation_count: Option<u32>,
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct S2Author {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct S2ExternalIds {
    #[serde(rename = "DOI")]
    doi: Option<String>,
}

#[derive(Debug, Deserialize)]
struct S2Pdf {
    url: Option<String>,
}

fn clean(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

fn normalize_paper(item: S2Paper) -> Paper {
    let paper_id = clean(item.paper_id);
    let title = clean(item.title).unwrap_or_default();
    let authors = item
        .authors
        .into_iter()
        .filter_map(|author| clean(author.name))
        .collect::<Vec<_>>();
    let journal = clean(item.venue);
    let doi = item
        .external_ids
        .and_then(|ids| clean(ids.doi))
        .and_then(|doi| normalize_doi(&doi));
    let pdf_url = item.open_access_pdf.and_then(|pdf| clean(pdf.url));
    let url = clean(item.url);
    let id = paper_id.map(|id| format!("s2-{id}"));
    Paper {
        id,
        title,
        authors,
        journal,
        year: item.year,
        doi,
        abstract_text: clean(item.abstract_text),
        pdf_url,
        url,
        source: Source::SemanticScholar,
        cited_by_count: item.citation_count,
        is_preprint: false,
        abstract_only: false,
        file_hash: None,
        pdf_rel_path: None,
        language: None,
        similarity: None,
    }
}

/// Semantic Scholar paper search client with its own sequential limiter
/// (1s spacing without an API key, 500ms with one), timeout, bounded retries,
/// and base URL override.
#[derive(Clone)]
pub struct SemanticScholarClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
    runtime: Option<Arc<SourceRuntime>>,
}

impl SemanticScholarClient {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        contact_email: &str,
    ) -> Result<Self, AppError> {
        let api_key = api_key.into();
        let has_api_key = !api_key.trim().is_empty();
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(user_agent(contact_email))
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            rate_limiter: Arc::new(RateLimiter::for_source(
                Source::SemanticScholar,
                limiter_config(
                    Source::SemanticScholar,
                    LimiterRole::SemanticScholar,
                    has_api_key,
                    false,
                    None,
                ),
                has_api_key,
            )),
            retry_delay: DEFAULT_RETRY_DELAY,
            runtime: None,
        })
    }

    pub fn with_runtime(mut self, runtime: Arc<SourceRuntime>) -> Self {
        self.runtime = Some(runtime);
        self.refresh_limits();
        self
    }

    pub fn refresh_limits(&self) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let settings = runtime.snapshot();
        let has_key = settings.has_key(Source::SemanticScholar);
        let interval = settings.semantic_scholar_interval();
        self.rate_limiter.reconfigure(
            limiter_config(
                Source::SemanticScholar,
                LimiterRole::SemanticScholar,
                has_key,
                false,
                interval,
            ),
            has_key,
        );
    }

    fn current_key(&self) -> String {
        match &self.runtime {
            Some(runtime) => runtime
                .snapshot()
                .semantic_scholar_api_key
                .trim()
                .to_string(),
            None => self.api_key.trim().to_string(),
        }
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.rate_limiter = Arc::new(RateLimiter::sequential(interval));
        self
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<Paper>, AppError> {
        self.search_with_category(query, limit, None).await
    }

    pub async fn search_with_category(
        &self,
        query: &str,
        limit: usize,
        category: Option<&str>,
    ) -> Result<Vec<Paper>, AppError> {
        let url = format!("{}/graph/v1/paper/search", self.base_url);
        let mut params = vec![
            ("query", query.to_string()),
            ("limit", limit.to_string()),
            ("fields", FIELDS.to_string()),
        ];
        let pub_type = match category.map(str::trim).filter(|s| !s.is_empty()) {
            Some("article") => Some("JournalArticle"),
            Some("preprint") => Some("Preprint"),
            Some("book") => Some("Book"),
            Some("book-chapter") => Some("BookSection"),
            Some("proceedings-article") => Some("Conference"),
            Some("dissertation") => Some("Dissertation"),
            _ => None,
        };
        if let Some(pt) = pub_type {
            params.push(("publicationTypes", pt.to_string()));
        }
        let api_key = self.current_key();
        let response = send_with_retry(
            &self.rate_limiter,
            self.retry_delay,
            "Semantic Scholar",
            || {
                let mut request = self.http.get(&url).query(&params);
                if !api_key.is_empty() {
                    request = request.header("x-api-key", &api_key);
                }
                request
            },
        )
        .await?;
        let parsed = response
            .json::<SearchResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("Semantic Scholar JSON: {err}")))?;
        Ok(parsed.data.into_iter().map(normalize_paper).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn search_maps_fields_and_ignores_tldr_as_abstract() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/graph/v1/paper/search"))
            .and(query_param("query", "kafein memori"))
            .and(query_param("limit", "10"))
            .and(query_param("fields", FIELDS))
            .and(header("x-api-key", "s2-key"))
            .and(header("user-agent", crate::source_http::USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "total": 1,
                "data": [{
                    "paperId": "abc123",
                    "title": "  Kafein dan memori  ",
                    "abstract": null,
                    "year": 2024,
                    "venue": "Journal of Tests",
                    "authors": [{"name": "Ana Rahma"}, {"name": "  "}],
                    "externalIds": {"DOI": "10.1234/ABC"},
                    "openAccessPdf": {"url": "https://example.org/p.pdf"},
                    "citationCount": 7,
                    "url": "https://www.semanticscholar.org/paper/abc123",
                    "tldr": {"model": "x", "text": "Ringkasan yang bukan abstrak"}
                }]
            })))
            .mount(&server)
            .await;
        let client = SemanticScholarClient::new(server.uri(), "s2-key", "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("kafein memori", 10).await.unwrap();
        assert_eq!(papers.len(), 1);
        let paper = &papers[0];
        assert_eq!(paper.id.as_deref(), Some("s2-abc123"));
        assert_eq!(paper.title, "Kafein dan memori");
        assert_eq!(paper.abstract_text, None);
        assert_eq!(paper.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(paper.journal.as_deref(), Some("Journal of Tests"));
        assert_eq!(paper.year, Some(2024));
        assert_eq!(paper.authors, vec!["Ana Rahma".to_string()]);
        assert_eq!(paper.pdf_url.as_deref(), Some("https://example.org/p.pdf"));
        assert_eq!(paper.cited_by_count, Some(7));
        assert_eq!(paper.source, Source::SemanticScholar);
        assert!(!paper.is_preprint);
        assert_eq!(
            paper.url.as_deref(),
            Some("https://www.semanticscholar.org/paper/abc123")
        );
    }

    #[tokio::test]
    async fn search_omits_api_key_header_when_empty() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/graph/v1/paper/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
            .mount(&server)
            .await;
        let client = SemanticScholarClient::new(server.uri(), "", "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        assert!(client.search("q", 10).await.unwrap().is_empty());
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(!requests[0].headers.contains_key("x-api-key"));
    }
}

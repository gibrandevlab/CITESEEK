// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{LimiterConfig, LimiterRole, limiter_config};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, send_with_retry, user_agent_with_contact,
};
use crate::source_settings::SourceRuntime;

#[derive(Debug, Deserialize)]
struct CrossrefResponse {
    message: Option<CrossrefWork>,
}

#[derive(Debug, Deserialize)]
struct CrossrefListResponse {
    message: Option<CrossrefList>,
}

#[derive(Debug, Deserialize)]
struct CrossrefList {
    #[serde(default)]
    items: Vec<CrossrefWork>,
}

#[derive(Debug, Deserialize)]
struct CrossrefWork {
    #[serde(rename = "DOI")]
    doi: Option<String>,
    #[serde(default)]
    title: Vec<String>,
    #[serde(default)]
    author: Vec<CrossrefAuthor>,
    #[serde(rename = "container-title", default)]
    container_title: Vec<String>,
    issued: Option<Issued>,
    r#abstract: Option<String>,
    #[serde(rename = "URL")]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CrossrefAuthor {
    given: Option<String>,
    family: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Issued {
    #[serde(rename = "date-parts", default)]
    date_parts: Vec<Vec<i32>>,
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

/// Crossref abstracts often contain JATS XML. Keep the text, drop the tags.
fn strip_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_work(work: CrossrefWork, requested_doi: Option<&str>) -> Paper {
    let title = work
        .title
        .into_iter()
        .find(|value| !value.trim().is_empty())
        .map(|value| strip_markup(&value))
        .unwrap_or_default();
    let authors = work
        .author
        .into_iter()
        .filter_map(|author| {
            let family = author.family.as_deref().map(str::trim).unwrap_or("");
            let given = author.given.as_deref().map(str::trim).unwrap_or("");
            let full = match (given.is_empty(), family.is_empty()) {
                (false, false) => format!("{given} {family}"),
                (true, false) => family.to_string(),
                (false, true) => given.to_string(),
                (true, true) => author.name.unwrap_or_default(),
            };
            non_empty(Some(full))
        })
        .collect::<Vec<_>>();
    let journal = work
        .container_title
        .into_iter()
        .find(|value| !value.trim().is_empty());
    let year = work.issued.and_then(|issued| {
        issued
            .date_parts
            .first()
            .and_then(|parts| parts.first().copied())
    });
    let abstract_text = work.r#abstract.and_then(|text| {
        let cleaned = strip_markup(&text);
        non_empty(Some(cleaned))
    });
    Paper {
        id: None,
        title,
        authors,
        journal,
        year,
        doi: requested_doi
            .and_then(normalize_doi)
            .or_else(|| work.doi.as_deref().and_then(normalize_doi)),
        abstract_text,
        pdf_url: None,
        url: non_empty(work.url),
        source: Source::Crossref,
        ..Paper::default()
    }
}

/// Fetch bibliographic metadata for one DOI from Crossref. Used by the upload
/// endpoint; Crossref as a search source is added in a later milestone.
pub async fn lookup_doi(
    http: &reqwest::Client,
    base_url: &str,
    doi: &str,
    contact_email: &str,
) -> Result<Option<Paper>, AppError> {
    use std::sync::OnceLock;
    // One shared queue for every DOI lookup, configured for the Crossref
    // public pool (5 req/s is safe even when the polite pool applies).
    static DOI_LIMITER: OnceLock<RateLimiter> = OnceLock::new();
    let limiter = DOI_LIMITER.get_or_init(|| {
        RateLimiter::for_source(
            Source::Crossref,
            limiter_config(
                Source::Crossref,
                LimiterRole::CrossrefDoi,
                false,
                false,
                None,
            ),
            false,
        )
    });
    let normalized =
        normalize_doi(doi).ok_or_else(|| AppError::BadRequest("DOI tidak valid".to_string()))?;
    let mut url = reqwest::Url::parse(base_url)
        .map_err(|err| AppError::Config(format!("CROSSREF_BASE_URL tidak valid: {err}")))?;
    let prefix = url.path().trim_end_matches('/').to_string();
    url.set_path(&format!("{prefix}/works/{normalized}"));
    if !contact_email.trim().is_empty() {
        url.query_pairs_mut()
            .append_pair("mailto", contact_email.trim());
    }
    let user_agent = user_agent_with_contact(contact_email);
    let response = match send_with_retry(limiter, DEFAULT_RETRY_DELAY, "Crossref", || {
        http.get(url.clone())
            .header(reqwest::header::USER_AGENT, &user_agent)
    })
    .await
    {
        Ok(response) => response,
        Err(AppError::Source(source_error))
            if source_error.kind == crate::source_error::ErrorKind::NotFound =>
        {
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    let parsed = response
        .json::<CrossrefResponse>()
        .await
        .map_err(|err| AppError::InvalidResponse(format!("respons Crossref: {err}")))?;
    Ok(parsed
        .message
        .map(|work| normalize_work(work, Some(&normalized))))
}

const CROSSREF_SELECT: &str = "DOI,title,author,container-title,issued,abstract,URL";

/// Crossref works search client with its own rate limiter, timeout, retries,
/// and base URL override for tests.
#[derive(Clone)]
pub struct CrossrefClient {
    http: reqwest::Client,
    base_url: String,
    contact_email: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
    runtime: Option<Arc<SourceRuntime>>,
}

impl CrossrefClient {
    pub fn new(base_url: impl Into<String>, contact_email: &str) -> Result<Self, AppError> {
        let email = contact_email.trim().to_string();
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(user_agent_with_contact(&email))
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        let polite = !email.is_empty();
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            contact_email: email,
            rate_limiter: Arc::new(RateLimiter::for_source(
                Source::Crossref,
                limiter_config(
                    Source::Crossref,
                    LimiterRole::CrossrefQuery,
                    false,
                    polite,
                    None,
                ),
                false,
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
        let polite = !runtime.snapshot().contact_email.trim().is_empty();
        self.rate_limiter.reconfigure(
            limiter_config(
                Source::Crossref,
                LimiterRole::CrossrefQuery,
                false,
                polite,
                None,
            ),
            false,
        );
    }

    fn current_email(&self) -> String {
        match &self.runtime {
            Some(runtime) => runtime.snapshot().contact_email.trim().to_string(),
            None => self.contact_email.trim().to_string(),
        }
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.rate_limiter = Arc::new(RateLimiter::for_source(
            Source::Crossref,
            LimiterConfig::new(interval, 1, 1, None),
            false,
        ));
        self
    }

    pub async fn search(&self, query: &str, rows: usize) -> Result<Vec<Paper>, AppError> {
        self.search_with_category(query, rows, None).await
    }

    pub async fn search_with_category(
        &self,
        query: &str,
        rows: usize,
        category: Option<&str>,
    ) -> Result<Vec<Paper>, AppError> {
        let email = self.current_email();
        let filter = match category.map(str::trim).filter(|s| !s.is_empty()) {
            Some("article") => "type:journal-article",
            Some("preprint") => "type:posted-content",
            Some("book") => "type:book",
            Some("book-chapter") => "type:book-chapter",
            Some("proceedings-article") => "type:proceedings-article",
            Some("dissertation") => "type:dissertation",
            Some("report") => "type:report",
            Some("dataset") => "type:dataset",
            _ => "type:journal-article",
        };
        let mut params: Vec<(&str, String)> = vec![
            ("query", query.to_string()),
            ("filter", filter.to_string()),
            ("rows", rows.to_string()),
            ("select", CROSSREF_SELECT.to_string()),
        ];
        if !email.is_empty() {
            params.push(("mailto", email.clone()));
        }
        let user_agent = user_agent_with_contact(&email);
        let url = format!("{}/works", self.base_url);
        let response = send_with_retry(&self.rate_limiter, self.retry_delay, "Crossref", || {
            self.http
                .get(&url)
                .query(&params)
                .header(reqwest::header::USER_AGENT, &user_agent)
        })
        .await?;
        apply_crossref_headers(&self.rate_limiter, response.headers());
        let parsed = response
            .json::<CrossrefListResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("Crossref JSON: {err}")))?;
        Ok(parsed
            .message
            .map(|list| {
                list.items
                    .into_iter()
                    .map(|work| normalize_work(work, None))
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// Parse a header such as `1s`, `60s`, or plain seconds.
fn parse_interval_header(raw: &str) -> Option<Duration> {
    let raw = raw.trim().to_ascii_lowercase();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(Duration::from_secs(seconds.max(1)));
    }
    let (number, unit) = raw.split_at(raw.find(|c: char| !c.is_ascii_digit()).unwrap_or(raw.len()));
    let value: f64 = number.parse().ok()?;
    match unit.trim() {
        "ms" => Some(Duration::from_millis((value as u64).max(1))),
        "s" | "sec" | "seconds" => Some(Duration::from_secs_f64(value.max(0.001))),
        "m" | "min" | "minutes" => Some(Duration::from_secs_f64((value * 60.0).max(0.001))),
        _ => None,
    }
}

fn apply_crossref_headers(limiter: &RateLimiter, headers: &reqwest::header::HeaderMap) {
    let header_str = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let limit = header_str("x-rate-limit-limit").and_then(|v| v.parse::<u64>().ok());
    let interval = header_str("x-rate-limit-interval").and_then(parse_interval_header);
    let concurrency = header_str("x-concurrency-limit").and_then(|v| v.parse::<usize>().ok());
    let spacing = match (limit, interval) {
        (Some(limit), Some(interval)) if limit > 0 => {
            let millis = (interval.as_millis() as u64 / limit).max(1);
            Some(Duration::from_millis(millis))
        }
        _ => None,
    };
    if spacing.is_some() || concurrency.is_some() {
        limiter.apply_provider_limits(spacing, concurrency);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn lookup_doi_maps_crossref_fields() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works/10.1234/abc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": {
                    "title": ["Judul <i>uji</i>"],
                    "author": [
                        {"given": "Ana", "family": "Rahma"},
                        {"name": "Konsorsium"}
                    ],
                    "container-title": ["Jurnal Uji"],
                    "issued": {"date-parts": [[2025, 1, 2]]},
                    "abstract": "<jats:p>Abstrak uji</jats:p>",
                    "URL": "https://doi.org/10.1234/abc"
                }
            })))
            .mount(&server)
            .await;
        let http = reqwest::Client::new();
        let paper = lookup_doi(&http, &server.uri(), "https://doi.org/10.1234/ABC", "a@b.c")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(paper.title, "Judul uji");
        assert_eq!(paper.authors, vec!["Ana Rahma", "Konsorsium"]);
        assert_eq!(paper.journal.as_deref(), Some("Jurnal Uji"));
        assert_eq!(paper.year, Some(2025));
        assert_eq!(paper.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(paper.abstract_text.as_deref(), Some("Abstrak uji"));
    }

    #[tokio::test]
    async fn lookup_doi_returns_none_for_unknown_doi() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works/10.1234/missing"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let paper = lookup_doi(
            &reqwest::Client::new(),
            &server.uri(),
            "10.1234/missing",
            "a@b.c",
        )
        .await
        .unwrap();
        assert!(paper.is_none());
    }

    #[tokio::test]
    async fn search_sends_params_and_maps_items() {
        use wiremock::matchers::{header, query_param};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .and(query_param("query", "kafein memori"))
            .and(query_param("filter", "type:journal-article"))
            .and(query_param("rows", "10"))
            .and(query_param("mailto", "test@example.org"))
            .and(query_param(
                "select",
                "DOI,title,author,container-title,issued,abstract,URL",
            ))
            .and(header(
                "user-agent",
                crate::source_http::user_agent_with_contact("test@example.org"),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ok",
                "message": {
                    "items": [{
                        "DOI": "10.1234/ABC",
                        "title": ["Judul <i>uji</i>"],
                        "author": [{"given": "Ana", "family": "Rahma"}],
                        "container-title": ["Jurnal Uji"],
                        "issued": {"date-parts": [[2025, 1, 2]]},
                        "abstract": "<jats:p>Abstrak uji</jats:p>",
                        "URL": "https://doi.org/10.1234/abc"
                    }]
                }
            })))
            .mount(&server)
            .await;
        let client = CrossrefClient::new(server.uri(), "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("kafein memori", 10).await.unwrap();
        assert_eq!(papers.len(), 1);
        assert_eq!(papers[0].title, "Judul uji");
        assert_eq!(papers[0].doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(papers[0].source, Source::Crossref);
        assert_eq!(papers[0].journal.as_deref(), Some("Jurnal Uji"));
    }

    #[tokio::test]
    async fn search_retries_transient_status() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": {"items": []}
            })))
            .mount(&server)
            .await;
        let client = CrossrefClient::new(server.uri(), "test@example.org")
            .unwrap()
            .with_retry_delay(Duration::from_millis(1))
            .with_min_interval(Duration::from_millis(0));
        assert!(client.search("q", 10).await.unwrap().is_empty());
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }
}

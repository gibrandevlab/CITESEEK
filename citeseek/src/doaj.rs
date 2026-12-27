// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{DOAJ_PAGE_SIZE_MAX, LimiterRole, limiter_config};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, send_with_retry, user_agent,
};

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<DoajResult>,
}

#[derive(Debug, Deserialize)]
struct DoajResult {
    id: Option<String>,
    bibjson: Option<Bibjson>,
}

#[derive(Debug, Deserialize)]
struct Bibjson {
    title: Option<String>,
    #[serde(default)]
    author: Vec<DoajAuthor>,
    journal: Option<DoajJournal>,
    year: Option<Value>,
    #[serde(rename = "abstract")]
    abstract_text: Option<String>,
    #[serde(default)]
    link: Vec<DoajLink>,
    #[serde(default)]
    identifier: Vec<DoajIdentifier>,
}

#[derive(Debug, Deserialize)]
struct DoajAuthor {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DoajJournal {
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DoajLink {
    #[serde(rename = "type")]
    kind: Option<String>,
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DoajIdentifier {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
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

fn parse_year(value: Option<Value>) -> Option<i32> {
    match value? {
        Value::String(text) => text.trim().parse::<i32>().ok(),
        Value::Number(number) => number.as_i64().and_then(|year| i32::try_from(year).ok()),
        _ => None,
    }
}

fn looks_like_pdf(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".pdf")
}

/// DOAJ metadata occasionally packs several authors into one `name` field,
/// e.g. "XU Aojie, WU Wenbo, WANG Ting". Split that into separate authors while
/// leaving a single "Family, Given" value untouched.
fn split_author_names(raw: &str) -> Vec<String> {
    let parts: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let looks_like_multiple_authors = parts.len() > 1
        && parts
            .iter()
            .all(|part| part.split_whitespace().count() >= 2);
    if looks_like_multiple_authors {
        parts.into_iter().map(str::to_string).collect()
    } else {
        vec![raw.trim().to_string()]
    }
}

fn normalize_result(result: DoajResult) -> Option<Paper> {
    let article_url = clean(result.id).map(|id| format!("https://doaj.org/article/{id}"));
    let bibjson = result.bibjson?;
    let title = clean(bibjson.title).unwrap_or_default();
    let authors = bibjson
        .author
        .into_iter()
        .filter_map(|author| clean(author.name))
        .flat_map(|name| split_author_names(&name))
        .collect::<Vec<_>>();
    let journal = bibjson.journal.and_then(|journal| clean(journal.title));
    let doi = bibjson
        .identifier
        .iter()
        .find(|identifier| {
            identifier
                .kind
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("doi"))
        })
        .and_then(|identifier| clean(identifier.id.clone()))
        .and_then(|doi| normalize_doi(&doi));
    let pdf_url = bibjson
        .link
        .iter()
        .filter_map(|link| clean(link.url.clone()))
        .find(|url| looks_like_pdf(url));
    let landing_url = bibjson
        .link
        .iter()
        .find(|link| {
            link.kind
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("fulltext"))
        })
        .and_then(|link| clean(link.url.clone()))
        .or_else(|| bibjson.link.iter().find_map(|link| clean(link.url.clone())));
    let url = landing_url.or_else(|| article_url.clone());
    let paper = Paper {
        id: article_url.or(url.clone()),
        title,
        authors,
        journal,
        year: parse_year(bibjson.year),
        doi,
        abstract_text: clean(bibjson.abstract_text),
        pdf_url,
        url,
        source: Source::Doaj,
        cited_by_count: None,
        is_preprint: false,
        abstract_only: false,
        file_hash: None,
        pdf_rel_path: None,
        language: None,
        similarity: None,
    };
    if paper.title.is_empty() && paper.id.is_none() {
        None
    } else {
        Some(paper)
    }
}

/// DOAJ article search client with its own limiter, timeout, retries, and base
/// URL override.
#[derive(Clone)]
pub struct DoajClient {
    http: reqwest::Client,
    base_url: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
}

impl DoajClient {
    pub fn new(base_url: impl Into<String>, contact_email: &str) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(user_agent(contact_email))
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            rate_limiter: Arc::new(RateLimiter::for_source(
                Source::Doaj,
                limiter_config(Source::Doaj, LimiterRole::Primary, false, false, None),
                false,
            )),
            retry_delay: DEFAULT_RETRY_DELAY,
        })
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.rate_limiter = Arc::new(RateLimiter::for_source(
            Source::Doaj,
            crate::source_config::LimiterConfig::new(interval, 1, 1, None),
            false,
        ));
        self
    }

    pub async fn search(&self, query: &str, page_size: usize) -> Result<Vec<Paper>, AppError> {
        let mut url = reqwest::Url::parse(&format!(
            "{}/api/v4/search/articles/",
            self.base_url.trim_end_matches('/')
        ))
        .map_err(|err| AppError::Config(format!("DOAJ_BASE_URL tidak valid: {err}")))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| AppError::Config("DOAJ_BASE_URL tidak dapat dipakai".to_string()))?;
            segments.pop_if_empty().push(query);
        }
        url.query_pairs_mut()
            .append_pair("pageSize", &page_size.min(DOAJ_PAGE_SIZE_MAX).to_string());
        let response = send_with_retry(&self.rate_limiter, self.retry_delay, "DOAJ", || {
            self.http.get(url.clone())
        })
        .await?;
        let parsed = response
            .json::<SearchResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("DOAJ JSON: {err}")))?;
        Ok(parsed
            .results
            .into_iter()
            .filter_map(normalize_result)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn splits_combined_doaj_author_names() {
        assert_eq!(
            split_author_names("XU Aojie, WU Wenbo, WANG Ting, FANG Yuan"),
            vec![
                "XU Aojie".to_string(),
                "WU Wenbo".to_string(),
                "WANG Ting".to_string(),
                "FANG Yuan".to_string()
            ]
        );
        // A single "Family, Given" value must not be split.
        assert_eq!(
            split_author_names("Rahma, A"),
            vec!["Rahma, A".to_string()]
        );
    }

    #[tokio::test]
    async fn search_encodes_query_and_maps_bibjson() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v4/search/articles/kafein"))
            .and(query_param("pageSize", "10"))
            .and(header("user-agent", crate::source_http::USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "total": 2,
                "results": [
                    {
                        "id": "abc123",
                        "bibjson": {
                            "title": "Kafein dan memori",
                            "author": [{"name": "Ana Rahma"}, {"name": " "}],
                            "journal": {"title": "Open Journal"},
                            "year": "2024",
                            "abstract": "Abstrak DOAJ.",
                            "identifier": [{"type": "doi", "id": "10.1234/ABC"}],
                            "link": [
                                {"type": "fulltext", "url": "https://example.org/landing"},
                                {"type": "fulltext", "url": "https://example.org/p.pdf"}
                            ]
                        }
                    },
                    {
                        "id": "def456",
                        "bibjson": {
                            "title": "Second DOAJ",
                            "year": 2023
                        }
                    }
                ]
            })))
            .mount(&server)
            .await;
        let client = DoajClient::new(server.uri(), "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("kafein", 10).await.unwrap();
        assert_eq!(papers.len(), 2);
        let first = &papers[0];
        assert_eq!(first.title, "Kafein dan memori");
        assert_eq!(first.authors, vec!["Ana Rahma".to_string()]);
        assert_eq!(first.journal.as_deref(), Some("Open Journal"));
        assert_eq!(first.year, Some(2024));
        assert_eq!(first.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(first.abstract_text.as_deref(), Some("Abstrak DOAJ."));
        assert_eq!(first.pdf_url.as_deref(), Some("https://example.org/p.pdf"));
        assert_eq!(first.url.as_deref(), Some("https://example.org/landing"));
        assert_eq!(first.source, Source::Doaj);
        assert_eq!(first.id.as_deref(), Some("https://doaj.org/article/abc123"));
        let second = &papers[1];
        assert_eq!(second.year, Some(2023));
        assert_eq!(
            second.url.as_deref(),
            Some("https://doaj.org/article/def456")
        );
    }
}

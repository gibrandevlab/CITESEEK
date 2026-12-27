// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{EUROPE_PMC_PAGE_SIZE_MAX, LimiterRole, limiter_config};
use crate::source_error::{ErrorKind, SourceError};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, send_with_retry, user_agent,
};

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(rename = "resultList", default)]
    result_list: ResultList,
    #[serde(rename = "errCode")]
    err_code: Option<String>,
    #[serde(rename = "errMsg")]
    err_msg: Option<String>,
    #[serde(rename = "nextCursorMark")]
    next_cursor_mark: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ResultList {
    #[serde(default)]
    result: Vec<EuropePmcItem>,
}

#[derive(Debug, Deserialize)]
struct EuropePmcItem {
    id: Option<String>,
    pmid: Option<String>,
    pmcid: Option<String>,
    doi: Option<String>,
    title: Option<String>,
    #[serde(rename = "authorString")]
    author_string: Option<String>,
    #[serde(rename = "journalTitle")]
    journal_title: Option<String>,
    #[serde(rename = "pubYear")]
    pub_year: Option<String>,
    #[serde(rename = "abstractText")]
    abstract_text: Option<String>,
    #[serde(rename = "hasPDF")]
    has_pdf: Option<String>,
    #[serde(rename = "fullTextUrlList")]
    full_text_url_list: Option<FullTextUrlList>,
}

#[derive(Debug, Deserialize)]
struct FullTextUrlList {
    #[serde(rename = "fullTextUrl", default)]
    full_text_url: Vec<FullTextUrl>,
}

#[derive(Debug, Deserialize)]
struct FullTextUrl {
    #[serde(rename = "documentStyle")]
    document_style: Option<String>,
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

fn parse_authors(raw: Option<String>) -> Vec<String> {
    raw.map(|text| {
        text.split(',')
            .filter_map(normalize_europepmc_author)
            .collect()
    })
    .unwrap_or_default()
}

/// Europe PMC's `authorString` lists authors as "Family Initials" (e.g.
/// "Rahma A, Santoso B."). Store them as "Family, Initials" so citation
/// formatters and BibTeX can tell family from given names unambiguously.
fn normalize_europepmc_author(name: &str) -> Option<String> {
    let trimmed = name.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.rsplitn(2, char::is_whitespace);
    let initials = parts.next().unwrap_or("").trim();
    let family = parts.next().unwrap_or("").trim();
    if !family.is_empty() && !initials.is_empty() && is_initials_token(initials) {
        Some(format!("{family}, {initials}"))
    } else {
        Some(trimmed.to_string())
    }
}

fn is_initials_token(token: &str) -> bool {
    let mut letters = 0usize;
    for ch in token.chars() {
        if ch == '.' {
            continue;
        }
        if !ch.is_alphabetic() || !ch.is_uppercase() {
            return false;
        }
        letters += 1;
    }
    (1..=4).contains(&letters)
}

fn normalize_item(item: EuropePmcItem) -> Paper {
    let pmid = clean(item.pmid);
    let pmcid = clean(item.pmcid);
    let id = clean(item.id);
    let url = if let Some(pmid) = &pmid {
        Some(format!("https://europepmc.org/article/MED/{pmid}"))
    } else if let Some(pmcid) = &pmcid {
        Some(format!("https://europepmc.org/article/PMC/{pmcid}"))
    } else {
        id.map(|id| format!("https://europepmc.org/article/{id}"))
    };
    let pdf_from_list = item.full_text_url_list.and_then(|list| {
        list.full_text_url.into_iter().find_map(|entry| {
            let is_pdf = entry
                .document_style
                .as_deref()
                .is_some_and(|style| style.eq_ignore_ascii_case("pdf"));
            if is_pdf { clean(entry.url) } else { None }
        })
    });
    let pdf_url = pdf_from_list.or_else(|| {
        if item
            .has_pdf
            .as_deref()
            .is_some_and(|flag| flag.eq_ignore_ascii_case("Y"))
        {
            pmcid
                .as_deref()
                .map(|pmcid| format!("https://europepmc.org/articles/{pmcid}?pdf=render"))
        } else {
            None
        }
    });
    Paper {
        id: url.clone(),
        title: clean(item.title).unwrap_or_default(),
        authors: parse_authors(item.author_string),
        journal: clean(item.journal_title),
        year: clean(item.pub_year).and_then(|year| year.parse::<i32>().ok()),
        doi: clean(item.doi).and_then(|doi| normalize_doi(&doi)),
        abstract_text: clean(item.abstract_text),
        pdf_url,
        url,
        source: Source::EuropePmc,
        cited_by_count: None,
        is_preprint: false,
        abstract_only: false,
        file_hash: None,
        pdf_rel_path: None,
        language: None,
        similarity: None,
    }
}

/// Europe PMC search client with its own limiter, timeout, bounded retries, and
/// base URL override.
#[derive(Clone)]
pub struct EuropePmcClient {
    http: reqwest::Client,
    base_url: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
}

impl EuropePmcClient {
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
                Source::EuropePmc,
                limiter_config(Source::EuropePmc, LimiterRole::Primary, false, false, None),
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
            Source::EuropePmc,
            crate::source_config::LimiterConfig::new(interval, 1, 1, None),
            false,
        ));
        self
    }

    pub async fn search(&self, query: &str, page_size: usize) -> Result<Vec<Paper>, AppError> {
        let (papers, _) = self.search_page(query, page_size, None).await?;
        Ok(papers)
    }

    pub async fn search_with_category(
        &self,
        query: &str,
        page_size: usize,
        category: Option<&str>,
    ) -> Result<Vec<Paper>, AppError> {
        let filtered = match category.map(str::trim).filter(|s| !s.is_empty()) {
            Some("article") => format!("({query}) AND (SRC:MED OR SRC:PMC)"),
            Some("preprint") => format!("({query}) AND SRC:PPR"),
            Some("book") | Some("book-chapter") => format!("({query}) AND SRC:NBK"),
            Some("dissertation") => format!("({query}) AND PUB_TYPE:\"thesis\""),
            Some("proceedings-article") => format!("({query}) AND PUB_TYPE:\"conference\""),
            _ => query.to_string(),
        };
        let (papers, _) = self.search_page(&filtered, page_size, None).await?;
        Ok(papers)
    }

    /// One page of `/search`. Pass the previous `nextCursorMark` for deep
    /// paging (plain page numbers stop at a few thousand results).
    pub async fn search_page(
        &self,
        query: &str,
        page_size: usize,
        cursor_mark: Option<&str>,
    ) -> Result<(Vec<Paper>, Option<String>), AppError> {
        let url = format!("{}/europepmc/webservices/rest/search", self.base_url);
        let mut params = vec![
            ("query", query.to_string()),
            ("format", "json".to_string()),
            (
                "pageSize",
                page_size.min(EUROPE_PMC_PAGE_SIZE_MAX).to_string(),
            ),
            ("resultType", "core".to_string()),
        ];
        if let Some(cursor) = cursor_mark {
            params.push(("cursorMark", cursor.to_string()));
        }
        // Europe PMC can report errors with HTTP 200 and an errCode field, so
        // retryable body errors are handled in this loop as well.
        let mut attempt: u32 = 0;
        loop {
            let response =
                send_with_retry(&self.rate_limiter, self.retry_delay, "Europe PMC", || {
                    self.http.get(&url).query(&params)
                })
                .await?;
            let body = response
                .text()
                .await
                .map_err(|err| AppError::InvalidResponse(format!("Europe PMC JSON: {err}")))?;
            let parsed: SearchResponse = serde_json::from_str(&body)
                .map_err(|err| AppError::InvalidResponse(format!("Europe PMC JSON: {err}")))?;
            if let Some(code) = parsed.err_code.as_deref().filter(|code| !code.is_empty()) {
                let kind = classify_err_code(code);
                let message = format!(
                    "Europe PMC errCode {code}: {}",
                    parsed.err_msg.as_deref().unwrap_or("tanpa pesan")
                );
                if kind.is_retryable() && attempt < crate::source_config::MAX_RETRIES {
                    let delay = crate::source_error::backoff_delay(self.retry_delay, attempt);
                    crate::source_http::sleep_or_cancel(delay, "Europe PMC", Source::EuropePmc)
                        .await?;
                    attempt += 1;
                    continue;
                }
                let source_error = SourceError::new(Source::EuropePmc, kind, message);
                if let Some((severity, text)) =
                    crate::source_error::notification_for(Source::EuropePmc, kind, false)
                {
                    crate::source_log::push_notice(Source::EuropePmc, kind, severity, text);
                }
                return Err(AppError::Source(Box::new(source_error)));
            }
            let papers = parsed
                .result_list
                .result
                .into_iter()
                .map(normalize_item)
                .filter(|paper| !paper.title.is_empty() || paper.id.is_some())
                .collect();
            return Ok((papers, parsed.next_cursor_mark));
        }
    }
}

fn classify_err_code(code: &str) -> ErrorKind {
    let lower = code.to_ascii_lowercase();
    if lower.contains("rate") || lower.contains("limit") || lower.contains("429") {
        ErrorKind::RateLimited
    } else if lower.contains("auth") || lower.contains("401") || lower.contains("403") {
        ErrorKind::AuthRequired
    } else if lower.contains("not found") || lower.contains("404") {
        ErrorKind::NotFound
    } else if lower.contains("bad") || lower.contains("400") || lower.contains("query") {
        ErrorKind::BadRequest
    } else {
        ErrorKind::ServerError
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn search_maps_core_results_and_pdf_links() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/europepmc/webservices/rest/search"))
            .and(query_param("query", "kafein memori"))
            .and(query_param("format", "json"))
            .and(query_param("pageSize", "10"))
            .and(query_param("resultType", "core"))
            .and(header(
                "user-agent",
                crate::source_http::USER_AGENT,
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "hitCount": 2,
                "resultList": {
                    "result": [
                        {
                            "id": "12345",
                            "pmid": "12345",
                            "pmcid": "PMC999",
                            "doi": "10.1234/ABC",
                            "title": "Kafein dan memori",
                            "authorString": "Rahma A, Santoso B.",
                            "journalTitle": "Journal of Tests",
                            "pubYear": "2024",
                            "abstractText": "Abstrak uji.",
                            "hasPDF": "Y",
                            "fullTextUrlList": {
                                "fullTextUrl": [
                                    {"availability": "Free", "documentStyle": "html", "site": "Europe_PMC", "url": "https://example.org/html"},
                                    {"availability": "Free", "documentStyle": "pdf", "site": "Europe_PMC", "url": "https://example.org/p.pdf"}
                                ]
                            }
                        },
                        {
                            "id": "67890",
                            "pmid": "67890",
                            "pmcid": "PMC777",
                            "title": "Second Paper",
                            "hasPDF": "Y",
                            "pubYear": "2023"
                        }
                    ]
                }
            })))
            .mount(&server)
            .await;
        let client = EuropePmcClient::new(server.uri(), "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("kafein memori", 10).await.unwrap();
        assert_eq!(papers.len(), 2);
        let first = &papers[0];
        assert_eq!(first.title, "Kafein dan memori");
        assert_eq!(
            first.authors,
            vec!["Rahma, A".to_string(), "Santoso, B".to_string()]
        );
        assert_eq!(first.journal.as_deref(), Some("Journal of Tests"));
        assert_eq!(first.year, Some(2024));
        assert_eq!(first.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(first.abstract_text.as_deref(), Some("Abstrak uji."));
        assert_eq!(first.pdf_url.as_deref(), Some("https://example.org/p.pdf"));
        assert_eq!(first.source, Source::EuropePmc);
        assert_eq!(
            first.id.as_deref(),
            Some("https://europepmc.org/article/MED/12345")
        );
        let second = &papers[1];
        assert_eq!(
            second.pdf_url.as_deref(),
            Some("https://europepmc.org/articles/PMC777?pdf=render")
        );
    }
}

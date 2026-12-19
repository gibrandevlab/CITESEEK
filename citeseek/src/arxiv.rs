// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{ARXIV_MAX_RESULTS_PER_QUERY, LimiterRole, limiter_config};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, send_with_retry, user_agent,
};
use crate::xml::{self, XmlNode};

const ARXIV_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

fn clean(text: String) -> Option<String> {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn normalize_entry(entry: &XmlNode) -> Paper {
    let id = entry.child("id").map(XmlNode::text_content).and_then(clean);
    let title = entry
        .child("title")
        .map(XmlNode::text_content)
        .and_then(clean)
        .unwrap_or_default();
    let abstract_text = entry
        .child("summary")
        .map(XmlNode::text_content)
        .and_then(clean);
    let authors = entry
        .find_all("author")
        .into_iter()
        .filter_map(|author| author.child("name"))
        .map(XmlNode::text_content)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    let published = entry
        .child("published")
        .map(XmlNode::text_content)
        .unwrap_or_default();
    let year = published.get(..4).and_then(|part| part.parse::<i32>().ok());
    let doi = entry
        .child("doi")
        .map(XmlNode::text_content)
        .and_then(|doi| normalize_doi(&doi));
    let journal = entry
        .child("journal_ref")
        .map(XmlNode::text_content)
        .and_then(clean);
    let link_pdf = entry
        .find_all("link")
        .into_iter()
        .find(|link| link.attr("title") == Some("pdf"))
        .and_then(|link| link.attr("href"))
        .map(|href| href.trim().to_string())
        .and_then(clean);
    let pdf_url = link_pdf.or_else(|| {
        id.as_deref().and_then(|id| {
            let tail = id.rsplit('/').next()?;
            if tail.is_empty() {
                None
            } else {
                Some(format!("https://arxiv.org/pdf/{tail}"))
            }
        })
    });
    Paper {
        url: id.clone(),
        id,
        title,
        authors,
        journal,
        year,
        doi,
        abstract_text,
        pdf_url,
        source: Source::Arxiv,
        cited_by_count: None,
        is_preprint: true,
        abstract_only: false,
        file_hash: None,
        pdf_rel_path: None,
        language: None,
        similarity: None,
    }
}

/// Parse an arXiv Atom feed into normalized papers. Entries without a title or
/// id are skipped.
pub fn parse_feed(xml_text: &str) -> Result<Vec<Paper>, AppError> {
    let roots = xml::parse(xml_text)?;
    let feed = xml::root(&roots, "feed")
        .ok_or_else(|| AppError::InvalidResponse("feed arXiv tidak ditemukan".to_string()))?;
    Ok(feed
        .children()
        .filter(|child| child.name == "entry")
        .map(normalize_entry)
        .filter(|paper| !paper.title.is_empty() || paper.id.is_some())
        .collect())
}

/// arXiv API client: one request every 3 seconds, sequential use (at most one
/// in-flight request), timeout, bounded retries, and base URL override.
#[derive(Clone)]
pub struct ArxivClient {
    http: reqwest::Client,
    base_url: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
    cache: Arc<Mutex<std::collections::HashMap<String, (tokio::time::Instant, Vec<Paper>)>>>,
}

impl ArxivClient {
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
                Source::Arxiv,
                limiter_config(Source::Arxiv, LimiterRole::Primary, false, false, None),
                false,
            )),
            retry_delay: DEFAULT_RETRY_DELAY,
            cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
        })
    }

    pub fn with_retry_delay(mut self, delay: Duration) -> Self {
        self.retry_delay = delay;
        self
    }

    pub fn with_min_interval(mut self, interval: Duration) -> Self {
        self.rate_limiter = Arc::new(RateLimiter::for_source(
            Source::Arxiv,
            crate::source_config::LimiterConfig::new(interval, 1, 1, None),
            false,
        ));
        self
    }

    pub async fn search(&self, query: &str, max_results: usize) -> Result<Vec<Paper>, AppError> {
        crate::source_log::push_notice(
            Source::Arxiv,
            crate::source_error::ErrorKind::Info,
            "info",
            "Mengambil data dari arXiv dengan jeda 3 detik per request sesuai aturan mereka.",
        );
        let cache_key = format!("{}|{}", query, max_results);
        {
            let mut cache = self.cache.lock().await;
            cache.retain(|_, (at, _)| at.elapsed() < ARXIV_CACHE_TTL);
            if let Some((_, papers)) = cache.get(&cache_key) {
                return Ok(papers.clone());
            }
        }
        let wanted = max_results.min(ARXIV_MAX_RESULTS_PER_QUERY);
        let page_size = wanted.min(crate::source_config::ARXIV_MAX_PAGE_SIZE);
        let url = format!("{}/api/query", self.base_url);
        let params = [
            ("search_query", format!("all:{query}")),
            ("start", "0".to_string()),
            ("max_results", page_size.to_string()),
            ("sortBy", "relevance".to_string()),
        ];
        let response = send_with_retry(&self.rate_limiter, self.retry_delay, "arXiv", || {
            self.http.get(&url).query(&params)
        })
        .await?;
        let body = response
            .text()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("arXiv XML: {err}")))?;
        let papers = parse_feed(&body)?;
        self.cache
            .lock()
            .await
            .insert(cache_key, (tokio::time::Instant::now(), papers.clone()));
        Ok(papers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom">
  <opensearch:totalResults xmlns:opensearch="http://a9.com/-/spec/opensearch/1.1/">2</opensearch:totalResults>
  <entry>
    <id>http://arxiv.org/abs/2401.00001v1</id>
    <published>2024-01-02T10:00:00Z</published>
    <title>Kafein  dan
      memori kerja</title>
    <summary>Abstrak arXiv pertama.</summary>
    <author><name>Ana Rahma</name></author>
    <author><name>Budi Santoso</name></author>
    <arxiv:doi>10.1234/ABC</arxiv:doi>
    <arxiv:journal_ref>Journal of Tests</arxiv:journal_ref>
    <link title="pdf" href="https://arxiv.org/pdf/2401.00001v1" rel="related" type="application/pdf"/>
  </entry>
  <entry>
    <id>http://arxiv.org/abs/2402.00002v2</id>
    <published>2024-02-03T08:00:00Z</published>
    <title>Without Link</title>
    <summary>Second abstract.</summary>
  </entry>
</feed>"#;

    #[test]
    fn parse_feed_maps_entries_and_marks_preprints() {
        let papers = parse_feed(FEED).unwrap();
        assert_eq!(papers.len(), 2);
        let first = &papers[0];
        assert_eq!(first.title, "Kafein dan memori kerja");
        assert_eq!(
            first.abstract_text.as_deref(),
            Some("Abstrak arXiv pertama.")
        );
        assert_eq!(
            first.authors,
            vec!["Ana Rahma".to_string(), "Budi Santoso".to_string()]
        );
        assert_eq!(first.year, Some(2024));
        assert_eq!(first.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(first.journal.as_deref(), Some("Journal of Tests"));
        assert_eq!(
            first.pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/2401.00001v1")
        );
        assert_eq!(first.source, Source::Arxiv);
        assert!(first.is_preprint);
        let second = &papers[1];
        assert_eq!(
            second.pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/2402.00002v2")
        );
        assert!(second.doi.is_none());
    }

    #[tokio::test]
    async fn search_sends_atom_query_and_parses_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/query"))
            .and(query_param("search_query", "all:kafein memori"))
            .and(query_param("start", "0"))
            .and(query_param("max_results", "10"))
            .and(query_param("sortBy", "relevance"))
            .and(header("user-agent", crate::source_http::USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string(FEED))
            .mount(&server)
            .await;
        let client = ArxivClient::new(server.uri(), "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("kafein memori", 10).await.unwrap();
        assert_eq!(papers.len(), 2);
        assert_eq!(papers[0].title, "Kafein dan memori kerja");
    }

    #[test]
    fn invalid_feed_returns_error() {
        assert!(parse_feed("<feed><entry></feed>").is_err());
    }
}

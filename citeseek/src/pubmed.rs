// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;
use crate::source_config::{LimiterRole, limiter_config};
use crate::source_http::{
    DEFAULT_RETRY_DELAY, DEFAULT_TIMEOUT, RateLimiter, send_with_retry, user_agent,
};
use crate::source_settings::SourceRuntime;
use crate::xml::{self, XmlNode};

fn clean(text: String) -> Option<String> {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn node_text(node: &XmlNode, name: &str) -> Option<String> {
    node.child(name).map(XmlNode::text_content).and_then(clean)
}

fn author_name(author: &XmlNode) -> Option<String> {
    if let Some(collective) = author.child("CollectiveName") {
        return clean(collective.text_content());
    }
    let family = author
        .child("LastName")
        .map(XmlNode::text_content)
        .unwrap_or_default();
    let given = author
        .child("ForeName")
        .or_else(|| author.child("Forename"))
        .or_else(|| author.child("Initials"))
        .map(XmlNode::text_content)
        .unwrap_or_default();
    let combined = format!("{} {}", given.trim(), family.trim())
        .trim()
        .to_string();
    clean(combined)
}

fn parse_year(article: &XmlNode, journal: Option<&XmlNode>) -> Option<i32> {
    let parse_text = |text: &str| {
        text.trim()
            .chars()
            .take(4)
            .collect::<String>()
            .parse::<i32>()
            .ok()
    };
    let journal_year = journal
        .and_then(|journal| journal.child("JournalIssue"))
        .and_then(|issue| issue.child("PubDate"))
        .and_then(|pub_date| {
            pub_date
                .child("Year")
                .map(XmlNode::text_content)
                .or_else(|| pub_date.child("MedlineDate").map(XmlNode::text_content))
        })
        .and_then(|text| parse_text(&text));
    journal_year.or_else(|| {
        article
            .child("ArticleDate")
            .and_then(|date| date.child("Year"))
            .map(XmlNode::text_content)
            .and_then(|text| parse_text(&text))
    })
}

fn abstract_text(article: &XmlNode) -> Option<String> {
    let abstract_node = article.child("Abstract")?;
    let parts: Vec<String> = abstract_node
        .children()
        .filter(|child| child.name == "AbstractText")
        .filter_map(|child| {
            let text = child.text_content();
            if text.is_empty() {
                return None;
            }
            match child
                .attr("Label")
                .map(str::trim)
                .filter(|label| !label.is_empty())
            {
                Some(label) => Some(format!("{label}: {text}")),
                None => Some(text),
            }
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn find_doi(article: &XmlNode, pubmed_data: Option<&XmlNode>) -> Option<String> {
    let from_ids = pubmed_data
        .and_then(|data| data.child("ArticleIdList"))
        .and_then(|list| {
            list.children()
                .filter(|child| child.name == "ArticleId")
                .filter(|child| {
                    child
                        .attr("IdType")
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("doi"))
                })
                .find_map(|child| clean(child.text_content()))
        });
    let from_location = article
        .children()
        .filter(|child| child.name == "ELocationID")
        .filter(|child| {
            child
                .attr("EIdType")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("doi"))
        })
        .find_map(|child| clean(child.text_content()));
    from_ids
        .or(from_location)
        .and_then(|doi| normalize_doi(&doi))
}

fn normalize_article(node: &XmlNode) -> Paper {
    let medline = node.child("MedlineCitation");
    let pmid = medline.and_then(|medline| node_text(medline, "PMID"));
    let article = medline.and_then(|medline| medline.child("Article"));
    let title = article
        .and_then(|article| node_text(article, "ArticleTitle"))
        .unwrap_or_default();
    let abstract_text = article.and_then(abstract_text);
    let authors = article
        .and_then(|article| article.child("AuthorList"))
        .map(|list| {
            list.children()
                .filter(|child| child.name == "Author")
                .filter_map(author_name)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let journal_node = article.and_then(|article| article.child("Journal"));
    let journal = journal_node.and_then(|journal| node_text(journal, "Title"));
    let year = article.and_then(|article| parse_year(article, journal_node));
    let pubmed_data = node.child("PubmedData");
    let doi = article.and_then(|article| find_doi(article, pubmed_data));
    let id = pmid
        .as_deref()
        .map(|pmid| format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"));
    Paper {
        id: id.clone(),
        title,
        authors,
        journal,
        year,
        doi,
        abstract_text,
        pdf_url: None,
        url: id,
        source: Source::PubMed,
        cited_by_count: None,
        is_preprint: false,
        abstract_only: false,
        file_hash: None,
        pdf_rel_path: None,
        language: None,
        similarity: None,
    }
}

/// Parse a PubMed efetch XML response into normalized papers.
pub fn parse_efetch(xml_text: &str) -> Result<Vec<Paper>, AppError> {
    let roots = xml::parse(xml_text)?;
    let set = xml::root(&roots, "PubmedArticleSet")
        .ok_or_else(|| AppError::InvalidResponse("PubmedArticleSet tidak ditemukan".to_string()))?;
    Ok(set
        .children()
        .filter(|child| child.name == "PubmedArticle")
        .map(normalize_article)
        .filter(|paper| !paper.title.is_empty() || paper.id.is_some())
        .collect())
}

/// PubMed E-utilities client (esearch JSON + efetch XML) with its own limiter,
/// timeout, bounded retries, and base URL override.
#[derive(Clone)]
pub struct PubMedClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    rate_limiter: Arc<RateLimiter>,
    retry_delay: Duration,
    contact_email: String,
    runtime: Option<Arc<SourceRuntime>>,
}

impl PubMedClient {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        contact_email: &str,
    ) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .user_agent(user_agent(contact_email))
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        let api_key = api_key.into();
        let has_key = !api_key.trim().is_empty();
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            rate_limiter: Arc::new(RateLimiter::for_source(
                Source::PubMed,
                limiter_config(Source::PubMed, LimiterRole::Primary, has_key, false, None),
                has_key,
            )),
            retry_delay: DEFAULT_RETRY_DELAY,
            contact_email: contact_email.trim().to_string(),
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
        let has_key = runtime.snapshot().has_key(Source::PubMed);
        self.rate_limiter.reconfigure(
            limiter_config(Source::PubMed, LimiterRole::Primary, has_key, false, None),
            has_key,
        );
    }

    fn current_key(&self) -> String {
        match &self.runtime {
            Some(runtime) => runtime.snapshot().ncbi_api_key.trim().to_string(),
            None => self.api_key.trim().to_string(),
        }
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
            Source::PubMed,
            crate::source_config::LimiterConfig::new(interval, 1, 1, None),
            false,
        ));
        self
    }

    pub async fn search(&self, query: &str, retmax: usize) -> Result<Vec<Paper>, AppError> {
        self.search_with_category(query, retmax, None).await
    }

    pub async fn search_with_category(
        &self,
        query: &str,
        retmax: usize,
        category: Option<&str>,
    ) -> Result<Vec<Paper>, AppError> {
        let api_key = self.current_key();
        let email = self.current_email();
        let term = match category.map(str::trim).filter(|s| !s.is_empty()) {
            Some("article") => format!("({query}) AND journal article[pt]"),
            Some("preprint") => format!("({query}) AND preprint[pt]"),
            Some("book") | Some("book-chapter") => {
                format!("({query}) AND books and documents[filter]")
            }
            _ => query.to_string(),
        };
        let mut esearch_params = vec![
            ("db", "pubmed".to_string()),
            ("term", term),
            ("retmode", "json".to_string()),
            ("retmax", retmax.to_string()),
            ("tool", "CiteSeek".to_string()),
        ];
        if !email.is_empty() {
            esearch_params.push(("email", email.clone()));
        }
        if !api_key.is_empty() {
            esearch_params.push(("api_key", api_key.clone()));
        }
        let esearch_url = format!("{}/entrez/eutils/esearch.fcgi", self.base_url);
        let response = send_with_retry(&self.rate_limiter, self.retry_delay, "PubMed", || {
            self.http.get(&esearch_url).query(&esearch_params)
        })
        .await?;
        let value = response
            .json::<Value>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("PubMed esearch JSON: {err}")))?;
        let ids: Vec<String> = value["esearchresult"]["idlist"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|id| id.trim().to_string())
                    .filter(|id| !id.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut efetch_params = vec![
            ("db", "pubmed".to_string()),
            ("id", ids.join(",")),
            ("retmode", "xml".to_string()),
            ("tool", "CiteSeek".to_string()),
        ];
        if !email.is_empty() {
            efetch_params.push(("email", email.clone()));
        }
        if !api_key.is_empty() {
            efetch_params.push(("api_key", api_key.clone()));
        }
        let efetch_url = format!("{}/entrez/eutils/efetch.fcgi", self.base_url);
        let response = send_with_retry(&self.rate_limiter, self.retry_delay, "PubMed", || {
            self.http.get(&efetch_url).query(&efetch_params)
        })
        .await?;
        let body = response
            .text()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("PubMed efetch XML: {err}")))?;
        parse_efetch(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const EFETCH: &str = r#"<?xml version="1.0"?>
<PubmedArticleSet>
  <PubmedArticle>
    <MedlineCitation>
      <PMID>12345</PMID>
      <Article>
        <Journal>
          <Title>Journal of Tests</Title>
          <JournalIssue><PubDate><Year>2024</Year></PubDate></JournalIssue>
        </Journal>
        <ArticleTitle>Kafein <i>dan</i> memori</ArticleTitle>
        <Abstract>
          <AbstractText Label="BACKGROUND">Latar belakang.</AbstractText>
          <AbstractText>Hasil utama.</AbstractText>
        </Abstract>
        <AuthorList>
          <Author><LastName>Rahma</LastName><ForeName>Ana</ForeName></Author>
          <Author><CollectiveName>Konsorsium Uji</CollectiveName></Author>
        </AuthorList>
        <ELocationID EIdType="doi">10.1234/ABC</ELocationID>
      </Article>
    </MedlineCitation>
    <PubmedData>
      <ArticleIdList>
        <ArticleId IdType="pubmed">12345</ArticleId>
        <ArticleId IdType="doi">10.1234/ABC</ArticleId>
      </ArticleIdList>
    </PubmedData>
  </PubmedArticle>
  <PubmedArticle>
    <MedlineCitation>
      <PMID>67890</PMID>
      <Article>
        <Journal>
          <Title>Second Journal</Title>
          <JournalIssue><PubDate><MedlineDate>2023 Jan-Feb</MedlineDate></PubDate></JournalIssue>
        </Journal>
        <ArticleTitle>Second Paper</ArticleTitle>
      </Article>
    </MedlineCitation>
  </PubmedArticle>
</PubmedArticleSet>"#;

    #[test]
    fn parse_efetch_maps_article_fields() {
        let papers = parse_efetch(EFETCH).unwrap();
        assert_eq!(papers.len(), 2);
        let first = &papers[0];
        assert_eq!(first.title, "Kafein dan memori");
        assert_eq!(
            first.abstract_text.as_deref(),
            Some("BACKGROUND: Latar belakang. Hasil utama.")
        );
        assert_eq!(
            first.authors,
            vec!["Ana Rahma".to_string(), "Konsorsium Uji".to_string()]
        );
        assert_eq!(first.journal.as_deref(), Some("Journal of Tests"));
        assert_eq!(first.year, Some(2024));
        assert_eq!(first.doi.as_deref(), Some("10.1234/abc"));
        assert_eq!(first.source, Source::PubMed);
        assert_eq!(
            first.id.as_deref(),
            Some("https://pubmed.ncbi.nlm.nih.gov/12345/")
        );
        assert_eq!(
            first.url.as_deref(),
            Some("https://pubmed.ncbi.nlm.nih.gov/12345/")
        );
        let second = &papers[1];
        assert_eq!(second.year, Some(2023));
        assert!(second.doi.is_none());
        assert!(second.abstract_text.is_none());
    }

    #[tokio::test]
    async fn search_runs_esearch_then_efetch_with_params() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/entrez/eutils/esearch.fcgi"))
            .and(query_param("db", "pubmed"))
            .and(query_param("term", "kafein memori"))
            .and(query_param("retmode", "json"))
            .and(query_param("retmax", "10"))
            .and(query_param("api_key", "ncbi-key"))
            .and(header("user-agent", crate::source_http::USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "esearchresult": {"idlist": ["12345"]}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/entrez/eutils/efetch.fcgi"))
            .and(query_param("db", "pubmed"))
            .and(query_param("id", "12345"))
            .and(query_param("retmode", "xml"))
            .and(query_param("api_key", "ncbi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_string(EFETCH))
            .mount(&server)
            .await;
        let client = PubMedClient::new(server.uri(), "ncbi-key", "test@example.org")
            .unwrap()
            .with_min_interval(Duration::from_millis(0));
        let papers = client.search("kafein memori", 10).await.unwrap();
        assert_eq!(papers.len(), 2);
        assert_eq!(papers[0].title, "Kafein dan memori");
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }
}

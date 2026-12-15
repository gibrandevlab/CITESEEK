use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;

const MAX_RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Deserialize)]
struct CrossrefResponse {
    message: Option<CrossrefWork>,
}

#[derive(Debug, Deserialize)]
struct CrossrefWork {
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
        if trimmed.is_empty() { None } else { Some(trimmed) }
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

fn normalize_work(work: CrossrefWork, requested_doi: &str) -> Paper {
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
    let year = work
        .issued
        .and_then(|issued| issued.date_parts.first().and_then(|parts| parts.first().copied()));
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
        doi: normalize_doi(requested_doi),
        abstract_text,
        pdf_url: None,
        url: non_empty(work.url),
        source: Source::Crossref,
        ..Paper::default()
    }
}

fn retryable(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

/// Fetch bibliographic metadata for one DOI from Crossref. Used by the upload
/// endpoint; Crossref as a search source is added in a later milestone.
pub async fn lookup_doi(
    http: &reqwest::Client,
    base_url: &str,
    doi: &str,
    contact_email: &str,
) -> Result<Option<Paper>, AppError> {
    let normalized = normalize_doi(doi)
        .ok_or_else(|| AppError::BadRequest("DOI tidak valid".to_string()))?;
    let mut url = reqwest::Url::parse(base_url)
        .map_err(|err| AppError::Config(format!("CROSSREF_BASE_URL tidak valid: {err}")))?;
    let prefix = url.path().trim_end_matches('/').to_string();
    url.set_path(&format!("{prefix}/works/{normalized}"));
    if !contact_email.trim().is_empty() {
        url.query_pairs_mut().append_pair("mailto", contact_email.trim());
    }
    let user_agent = format!("CiteSeek/0.1 (mailto:{})", contact_email.trim());
    for attempt in 0..=MAX_RETRIES {
        let response = http
            .get(url.clone())
            .header(reqwest::header::USER_AGENT, &user_agent)
            .send()
            .await
            .map_err(|err| AppError::External(format!("Crossref gagal dihubungi: {err}")))?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if retryable(status) && attempt < MAX_RETRIES {
            tokio::time::sleep(RETRY_DELAY * (1u32 << attempt)).await;
            continue;
        }
        if !status.is_success() {
            return Err(AppError::External(format!(
                "Crossref mengembalikan HTTP {status}"
            )));
        }
        let parsed = response
            .json::<CrossrefResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("respons Crossref: {err}")))?;
        return Ok(parsed
            .message
            .map(|work| normalize_work(work, &normalized)));
    }
    Err(AppError::External("Crossref gagal setelah beberapa percobaan".to_string()))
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
}

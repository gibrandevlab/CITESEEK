// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Runtime source settings (optional API keys, contact email, per-source
//! toggles, verbose logging) plus the Settings HTTP handlers.
//!
//! Keys live only in the local SQLite `app_settings` table (the data dir is
//! git-ignored) or in the user's `.env`; nothing is sent to a CiteSeek server.
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;

use crate::AppState;
use crate::errors::AppError;
use crate::models::Source;
use crate::source_config::{
    DOAJ_MIN_INTERVAL, DOAJ_PAGE_SIZE_MAX, EUROPE_PMC_PAGE_SIZE_MAX, OPENALEX_MIN_INTERVAL_NO_KEY,
    OPENALEX_PER_PAGE_MAX, PUBMED_MIN_INTERVAL_NO_KEY, SEMANTIC_SCHOLAR_MIN_INTERVAL,
    source_display_name,
};
use crate::source_error::classify_http;
use crate::source_http::DEFAULT_TIMEOUT;

pub const KEY_OPENALEX: &str = "source.openalex_api_key";
pub const KEY_SEMANTIC_SCHOLAR: &str = "source.semantic_scholar_api_key";
pub const KEY_NCBI: &str = "source.ncbi_api_key";
pub const KEY_EMAIL: &str = "source.contact_email";
pub const KEY_VERBOSE: &str = "source.verbose";
pub const KEY_S2_INTERVAL: &str = "source.semantic_scholar_interval_ms";

pub fn key_enabled(source: Source) -> String {
    format!("source.enabled.{}", source.as_str())
}

/// User-configurable source settings. All keys and the email are optional.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SourceSettings {
    pub openalex_api_key: String,
    pub semantic_scholar_api_key: String,
    pub ncbi_api_key: String,
    pub contact_email: String,
    pub openalex_enabled: bool,
    pub crossref_enabled: bool,
    pub semantic_scholar_enabled: bool,
    pub arxiv_enabled: bool,
    pub pubmed_enabled: bool,
    pub europe_pmc_enabled: bool,
    pub doaj_enabled: bool,
    pub verbose: bool,
    /// Optional manual Semantic Scholar spacing in milliseconds. Empty = default 1000.
    pub semantic_scholar_interval_ms: Option<u64>,
}

impl Default for SourceSettings {
    fn default() -> Self {
        Self {
            openalex_api_key: String::new(),
            semantic_scholar_api_key: String::new(),
            ncbi_api_key: String::new(),
            contact_email: String::new(),
            openalex_enabled: true,
            crossref_enabled: true,
            semantic_scholar_enabled: true,
            arxiv_enabled: true,
            pubmed_enabled: true,
            europe_pmc_enabled: true,
            doaj_enabled: true,
            verbose: false,
            semantic_scholar_interval_ms: None,
        }
    }
}

impl SourceSettings {
    pub fn from_config(config: &crate::Config) -> Self {
        Self {
            openalex_api_key: config.openalex_api_key.trim().to_string(),
            semantic_scholar_api_key: config.semantic_scholar_api_key.trim().to_string(),
            ncbi_api_key: config.ncbi_api_key.trim().to_string(),
            contact_email: config.contact_email.trim().to_string(),
            ..Self::default()
        }
    }

    pub fn key_for(&self, source: Source) -> String {
        match source {
            Source::OpenAlex => self.openalex_api_key.trim().to_string(),
            Source::SemanticScholar => self.semantic_scholar_api_key.trim().to_string(),
            Source::PubMed => self.ncbi_api_key.trim().to_string(),
            _ => String::new(),
        }
    }

    pub fn has_key(&self, source: Source) -> bool {
        !self.key_for(source).is_empty()
    }

    pub fn enabled(&self, source: Source) -> bool {
        match source {
            Source::OpenAlex => self.openalex_enabled,
            Source::Crossref => self.crossref_enabled,
            Source::SemanticScholar => self.semantic_scholar_enabled,
            Source::Arxiv => self.arxiv_enabled,
            Source::PubMed => self.pubmed_enabled,
            Source::EuropePmc => self.europe_pmc_enabled,
            Source::Doaj => self.doaj_enabled,
            Source::JurnalBsi => true,
            Source::Upload => true,
        }
    }

    pub fn set_enabled(&mut self, source: Source, value: bool) {
        match source {
            Source::OpenAlex => self.openalex_enabled = value,
            Source::Crossref => self.crossref_enabled = value,
            Source::SemanticScholar => self.semantic_scholar_enabled = value,
            Source::Arxiv => self.arxiv_enabled = value,
            Source::PubMed => self.pubmed_enabled = value,
            Source::EuropePmc => self.europe_pmc_enabled = value,
            Source::Doaj => self.doaj_enabled = value,
            Source::JurnalBsi => {}
            Source::Upload => {}
        }
    }

    pub fn semantic_scholar_interval(&self) -> Option<Duration> {
        self.semantic_scholar_interval_ms
            .filter(|value| *value > 0)
            .map(Duration::from_millis)
    }

    fn secrets(&self) -> Vec<String> {
        [
            self.openalex_api_key.as_str(),
            self.semantic_scholar_api_key.as_str(),
            self.ncbi_api_key.as_str(),
            self.contact_email.as_str(),
        ]
        .into_iter()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
    }
}

/// Shared, hot-reloadable settings used by every source client.
#[derive(Clone)]
pub struct SourceRuntime {
    inner: Arc<RwLock<SourceSettings>>,
}

impl SourceRuntime {
    pub fn new(settings: SourceSettings) -> Self {
        crate::source_log::set_secrets(settings.secrets());
        crate::source_log::set_verbose(settings.verbose);
        Self {
            inner: Arc::new(RwLock::new(settings)),
        }
    }

    pub fn snapshot(&self) -> SourceSettings {
        self.inner
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn replace(&self, settings: SourceSettings) {
        crate::source_log::set_verbose(settings.verbose);
        crate::source_log::set_secrets(settings.secrets());
        if let Ok(mut guard) = self.inner.write() {
            *guard = settings;
        }
    }

    pub fn enabled(&self, source: Source) -> bool {
        self.inner
            .read()
            .map(|guard| guard.enabled(source))
            .unwrap_or(true)
    }
}

/// Load persisted settings from SQLite, falling back to the config/env values
/// when a key has never been written by the user.
pub async fn load_from_db(pool: &SqlitePool, base: &SourceSettings) -> SourceSettings {
    let mut settings = base.clone();
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM app_settings WHERE key LIKE 'source.%'")
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    for (key, value) in rows {
        match key.as_str() {
            KEY_OPENALEX => settings.openalex_api_key = value,
            KEY_SEMANTIC_SCHOLAR => settings.semantic_scholar_api_key = value,
            KEY_NCBI => settings.ncbi_api_key = value,
            KEY_EMAIL => settings.contact_email = value,
            KEY_VERBOSE => settings.verbose = value == "1" || value == "true",
            KEY_S2_INTERVAL => {
                settings.semantic_scholar_interval_ms = value.trim().parse::<u64>().ok()
            }
            other => {
                if let Some(slug) = other.strip_prefix("source.enabled.")
                    && let Some(source) = Source::from_db(slug)
                {
                    settings.set_enabled(source, value == "1" || value == "true");
                }
            }
        }
    }
    settings
}

pub async fn save_to_db(pool: &SqlitePool, settings: &SourceSettings) -> Result<(), AppError> {
    let mut entries: Vec<(String, String)> = vec![
        (
            KEY_OPENALEX.to_string(),
            settings.openalex_api_key.trim().to_string(),
        ),
        (
            KEY_SEMANTIC_SCHOLAR.to_string(),
            settings.semantic_scholar_api_key.trim().to_string(),
        ),
        (
            KEY_NCBI.to_string(),
            settings.ncbi_api_key.trim().to_string(),
        ),
        (
            KEY_EMAIL.to_string(),
            settings.contact_email.trim().to_string(),
        ),
        (
            KEY_VERBOSE.to_string(),
            if settings.verbose { "1" } else { "0" }.to_string(),
        ),
        (
            KEY_S2_INTERVAL.to_string(),
            settings
                .semantic_scholar_interval_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ),
    ];
    for source in [
        Source::OpenAlex,
        Source::Crossref,
        Source::SemanticScholar,
        Source::Arxiv,
        Source::PubMed,
        Source::EuropePmc,
        Source::Doaj,
    ] {
        entries.push((
            key_enabled(source),
            if settings.enabled(source) { "1" } else { "0" }.to_string(),
        ));
    }
    for (key, value) in entries {
        sqlx::query(
            "INSERT INTO app_settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(pool)
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

pub async fn get_source_settings(State(state): State<AppState>) -> Json<SourceSettings> {
    Json(state.source_runtime.snapshot())
}

pub async fn update_source_settings(
    State(state): State<AppState>,
    Json(input): Json<SourceSettings>,
) -> Result<Json<SourceSettings>, AppError> {
    let mut cleaned = input;
    cleaned.openalex_api_key = cleaned.openalex_api_key.trim().to_string();
    cleaned.semantic_scholar_api_key = cleaned.semantic_scholar_api_key.trim().to_string();
    cleaned.ncbi_api_key = cleaned.ncbi_api_key.trim().to_string();
    cleaned.contact_email = cleaned.contact_email.trim().to_string();
    if cleaned.contact_email.chars().any(char::is_whitespace) {
        return Err(AppError::BadRequest(
            "email harus satu alamat tanpa spasi".to_string(),
        ));
    }
    save_to_db(&state.db, &cleaned).await?;
    state.source_runtime.replace(cleaned.clone());
    state.refresh_source_clients();
    Ok(Json(cleaned))
}

fn source_from_slug(slug: &str) -> Option<Source> {
    match slug {
        "openalex" => Some(Source::OpenAlex),
        "crossref" => Some(Source::Crossref),
        "semantic_scholar" | "semantic-scholar" => Some(Source::SemanticScholar),
        "arxiv" => Some(Source::Arxiv),
        "pubmed" => Some(Source::PubMed),
        "europe_pmc" | "europe-pmc" => Some(Source::EuropePmc),
        "doaj" => Some(Source::Doaj),
        _ => None,
    }
}

#[derive(Debug, Serialize)]
pub struct TestConnectionOutput {
    pub source: String,
    pub label: String,
    pub ok: bool,
    pub status: Option<u16>,
    pub message: String,
    pub detail: Option<String>,
}

/// Small probe request per source for the "Tes koneksi" button. Uses the
/// user's optional key/email and never logs secrets.
pub async fn test_connection(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<TestConnectionOutput>, AppError> {
    let Some(source) = source_from_slug(&slug) else {
        return Err(AppError::BadRequest(format!(
            "sumber tidak dikenal: {slug}"
        )));
    };
    let settings = state.source_runtime.snapshot();
    let client = reqwest::Client::builder()
        .timeout(DEFAULT_TIMEOUT)
        .build()
        .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
    let result = probe_source(&state, &client, source, &settings).await;
    match result {
        Ok((status, detail)) => Ok(Json(TestConnectionOutput {
            source: source.as_str().to_string(),
            label: source_display_name(source).to_string(),
            ok: status.is_success(),
            status: Some(status.as_u16()),
            message: if status.is_success() {
                "Koneksi berhasil.".to_string()
            } else {
                format!("Sumber mengembalikan HTTP {status}.")
            },
            detail,
        })),
        Err(err) => Ok(Json(TestConnectionOutput {
            source: source.as_str().to_string(),
            label: source_display_name(source).to_string(),
            ok: false,
            status: None,
            message: format!("Tidak dapat terhubung: {err}"),
            detail: None,
        })),
    }
}

async fn probe_source(
    state: &AppState,
    client: &reqwest::Client,
    source: Source,
    settings: &SourceSettings,
) -> Result<(StatusCode, Option<String>), String> {
    let config = &state.config;
    let email = settings.contact_email.trim();
    let key = settings.key_for(source);
    let request = match source {
        Source::OpenAlex => {
            let mut url = reqwest::Url::parse(&format!(
                "{}/works?search=citeseek&per-page=1",
                config.openalex_base_url.trim_end_matches('/')
            ))
            .map_err(|err| err.to_string())?;
            if !key.is_empty() {
                url.query_pairs_mut().append_pair("api_key", &key);
            }
            client
                .get(url)
                .header(reqwest::header::USER_AGENT, crate::source_http::USER_AGENT)
        }
        Source::Crossref => {
            let mut url = reqwest::Url::parse(&format!(
                "{}/works?query=citeseek&rows=1",
                config.crossref_base_url.trim_end_matches('/')
            ))
            .map_err(|err| err.to_string())?;
            if !email.is_empty() {
                url.query_pairs_mut().append_pair("mailto", email);
            }
            client.get(url).header(
                reqwest::header::USER_AGENT,
                crate::source_http::user_agent_with_contact(email),
            )
        }
        Source::SemanticScholar => {
            let url = format!(
                "{}/graph/v1/paper/search?query=citeseek&limit=1&fields=title",
                config.semantic_scholar_base_url.trim_end_matches('/')
            );
            let mut builder = client.get(url);
            if !key.is_empty() {
                builder = builder.header("x-api-key", &key);
            }
            builder
        }
        Source::Arxiv => {
            let url = format!(
                "{}/api/query?search_query=all:citeseek&max_results=1",
                config.arxiv_base_url.trim_end_matches('/')
            );
            client.get(url)
        }
        Source::PubMed => {
            let mut url = reqwest::Url::parse(&format!(
                "{}/entrez/eutils/esearch.fcgi",
                config.pubmed_base_url.trim_end_matches('/')
            ))
            .map_err(|err| err.to_string())?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("db", "pubmed");
                pairs.append_pair("term", "citeseek");
                pairs.append_pair("retmode", "json");
                pairs.append_pair("retmax", "1");
                pairs.append_pair("tool", "CiteSeek");
                if !email.is_empty() {
                    pairs.append_pair("email", email);
                }
                if !key.is_empty() {
                    pairs.append_pair("api_key", &key);
                }
            }
            client.get(url)
        }
        Source::EuropePmc => {
            let url = format!(
                "{}/europepmc/webservices/rest/search?query=citeseek&format=json&pageSize=1",
                config.europe_pmc_base_url.trim_end_matches('/')
            );
            client.get(url)
        }
        Source::Doaj => {
            let url = format!(
                "{}/api/v4/search/articles/citeseek?pageSize=1",
                config.doaj_base_url.trim_end_matches('/')
            );
            client.get(url)
        }
        Source::JurnalBsi => return Err("gunakan sinkronisasi OAI-PMH untuk UBSI e-Journal".to_string()),
        Source::Upload => return Err("sumber unggahan tidak dapat diuji".to_string()),
    };
    let response = request.send().await.map_err(|err| err.to_string())?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let detail = if status.is_success() {
        None
    } else {
        let kind = classify_http(source, status, &body);
        let (_severity, message) =
            crate::source_error::notification_for(source, kind, settings.has_key(source))
                .unwrap_or(("warning", format!("HTTP {status}")));
        Some(format!("{}: {message}", kind.as_str()))
    };
    Ok((status, detail))
}

/// Redacted log export for GitHub issues.
pub async fn export_logs(State(_state): State<AppState>) -> Response {
    let content = crate::source_log::export_logs();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"citeseek-log.txt\""),
    );
    (StatusCode::OK, headers, content).into_response()
}

/// Machine-readable description of the defaults, shown on the Settings page
/// so users can verify limits without reading the source code.
pub async fn source_limits() -> Json<serde_json::Value> {
    Json(json!({
        "openalex": {
            "min_interval_ms_no_key": OPENALEX_MIN_INTERVAL_NO_KEY.as_millis() as u64,
            "per_page_max": OPENALEX_PER_PAGE_MAX,
        },
        "semantic_scholar": {
            "min_interval_ms": SEMANTIC_SCHOLAR_MIN_INTERVAL.as_millis() as u64,
        },
        "pubmed": {
            "min_interval_ms_no_key": PUBMED_MIN_INTERVAL_NO_KEY.as_millis() as u64,
        },
        "europe_pmc": {
            "min_interval_ms": crate::source_config::EUROPE_PMC_MIN_INTERVAL.as_millis() as u64,
            "page_size_max": EUROPE_PMC_PAGE_SIZE_MAX,
        },
        "doaj": {
            "min_interval_ms": DOAJ_MIN_INTERVAL.as_millis() as u64,
            "page_size_max": DOAJ_PAGE_SIZE_MAX,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_optional_and_do_not_require_contact_email() {
        let settings = SourceSettings::default();
        assert!(settings.contact_email.is_empty());
        assert!(settings.openalex_api_key.is_empty());
        assert!(settings.enabled(Source::OpenAlex));
        assert!(settings.semantic_scholar_interval().is_none());
    }

    #[test]
    fn source_defaults_match_config() {
        let settings = SourceSettings::default();
        assert!(settings.enabled(Source::Doaj));
        assert!(!settings.has_key(Source::SemanticScholar));
    }
}

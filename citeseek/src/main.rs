// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
mod answer;
mod api;
mod arxiv;
mod chat;
mod collections;
mod compare;
mod config;
mod crossref;
mod db;
mod doaj;
mod embeddings;
mod errors;
mod europe_pmc;
mod export;
mod history;
mod ingestion;
mod llm;
mod models;
mod openalex;
mod papers;
mod prompts;
mod pubmed;
mod search;
mod semantic_scholar;
mod source_http;
mod store;
mod vector;
mod xml;

pub const ENGINE_SIGNATURE: &str = "gibrandevlab-citeseek-agpl3-2026";

#[cfg(test)]
mod e2e_tests;

use std::time::Duration;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post};
use axum::{response::Html, Json, Router};
use arxiv::ArxivClient;
use config::Config;
use crossref::CrossrefClient;
use embeddings::EmbeddingClient;
use doaj::DoajClient;
use europe_pmc::EuropePmcClient;
use errors::AppError;
use ingestion::PdfConverter;
use llm::LlmClient;
use openalex::OpenAlexClient;
use pubmed::PubMedClient;
use semantic_scholar::SemanticScholarClient;
use serde_json::json;
use sqlx::MySqlPool;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: MySqlPool,
    pub openalex: OpenAlexClient,
    pub crossref: CrossrefClient,
    pub semantic_scholar: SemanticScholarClient,
    pub arxiv: ArxivClient,
    pub pubmed: PubMedClient,
    pub europe_pmc: EuropePmcClient,
    pub doaj: DoajClient,
    pub llm: LlmClient,
    pub embed: EmbeddingClient,
    pub converter: PdfConverter,
    pub http: reqwest::Client,
}

impl AppState {
    pub fn from_config(config: Config, db: MySqlPool) -> Result<Self, AppError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let openalex = OpenAlexClient::new(
            &config.openalex_base_url,
            &config.openalex_api_key,
            &config.contact_email,
        )?;
        let crossref = CrossrefClient::new(
            &config.crossref_base_url,
            &config.contact_email,
        )?;
        let semantic_scholar = SemanticScholarClient::new(
            &config.semantic_scholar_base_url,
            &config.semantic_scholar_api_key,
            &config.contact_email,
        )?;
        let arxiv = ArxivClient::new(&config.arxiv_base_url, &config.contact_email)?;
        let pubmed = PubMedClient::new(
            &config.pubmed_base_url,
            &config.ncbi_api_key,
            &config.contact_email,
        )?;
        let europe_pmc = EuropePmcClient::new(
            &config.europe_pmc_base_url,
            &config.contact_email,
        )?;
        let doaj = DoajClient::new(&config.doaj_base_url, &config.contact_email)?;
        let llm = LlmClient::from_config(&config)?;
        let embed = EmbeddingClient::from_config(&config)?;
        let converter = PdfConverter::new(config.python_bin.clone());
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .user_agent(source_http::user_agent(&config.contact_email))
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            config,
            db,
            openalex,
            crossref,
            semantic_scholar,
            arxiv,
            pubmed,
            europe_pmc,
            doaj,
            llm,
            embed,
            converter,
            http,
        })
    }
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../static/index.html"))
}

async fn chat_page() -> Html<&'static str> {
    Html(include_str!("../static/chat.html"))
}

async fn collections_page() -> Html<&'static str> {
    Html(include_str!("../static/collections.html"))
}

async fn history_page() -> Html<&'static str> {
    Html(include_str!("../static/riwayat.html"))
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/chat", get(chat_page))
        .route("/koleksi", get(collections_page))
        .route("/riwayat", get(history_page))
        .route("/api/health", get(health))
        .route("/api/search", post(api::start_search))
        .route("/api/jobs/{id}", get(api::get_job))
        .route(
            "/api/collections",
            get(api::list_collections).post(api::create_collection),
        )
        .route(
            "/api/collections/{id}",
            patch(api::rename_collection).delete(api::delete_collection),
        )
        .route(
            "/api/collections/{id}/papers",
            get(api::list_collection_papers).post(api::save_paper),
        )
        .route(
            "/api/collections/{id}/papers/{paper_id}",
            delete(api::remove_paper),
        )
        .route("/api/collections/{id}/upload", post(api::upload_paper))
        .route(
            "/api/collections/{id}/compare",
            post(api::start_compare),
        )
        .route("/api/chat", post(api::start_chat))
        .route("/api/history", get(api::list_history))
        .route("/api/export/citations", get(api::export_citations))
        .route("/api/papers/{id}/pdf", get(api::get_paper_pdf))
        .layer(DefaultBodyLimit::max(60 * 1024 * 1024))
        .with_state(state)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "citeseek=info,axum=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let config = Config::from_env();
    let missing = config.missing_required();
    if !missing.is_empty() {
        tracing::warn!(
            missing = ?missing,
            "variabel lingkungan belum diisi; fitur LLM tidak akan berjalan"
        );
    }
    if config.database_url.is_empty() {
        anyhow::bail!(
            "DATABASE_URL belum diisi; isi .env dengan mysql://USER:PASSWORD@127.0.0.1:3306/citeseek"
        );
    }
    let pool = db::init_db(&config.database_url).await?;
    let bind_addr = config.bind_addr.clone();
    let app = build_router(AppState::from_config(config, pool)?);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    tracing::info!(
        engine_signature = ENGINE_SIGNATURE,
        "CiteSeek berjalan di http://{bind_addr}"
    );
    axum::serve(listener, app).await?;
    Ok(())
}

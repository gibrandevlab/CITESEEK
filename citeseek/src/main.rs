mod answer;
mod api;
mod config;
mod db;
mod embeddings;
mod errors;
mod ingestion;
mod llm;
mod models;
mod openalex;
mod papers;
mod prompts;
mod search;
mod store;
mod vector;

use std::time::Duration;

use axum::routing::{get, post};
use axum::{response::Html, Json, Router};
use config::Config;
use embeddings::EmbeddingClient;
use errors::AppError;
use ingestion::PdfConverter;
use llm::LlmClient;
use openalex::OpenAlexClient;
use serde_json::json;
use sqlx::MySqlPool;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: MySqlPool,
    pub openalex: OpenAlexClient,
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
        let llm = LlmClient::from_config(&config)?;
        let embed = EmbeddingClient::from_config(&config)?;
        let converter = PdfConverter::new(config.python_bin.clone());
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .user_agent("CiteSeek/0.1")
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            config,
            db,
            openalex,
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

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/health", get(health))
        .route("/api/search", post(api::start_search))
        .route("/api/jobs/{id}", get(api::get_job))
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
    tracing::info!("CiteSeek berjalan di http://{bind_addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

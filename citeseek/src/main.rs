mod config;
mod db;
mod errors;
mod llm;
mod models;
mod openalex;
mod papers;
mod prompts;

use axum::routing::get;
use axum::{response::Html, Json, Router};
use config::Config;
use serde_json::json;
use sqlx::MySqlPool;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: MySqlPool,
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
    let app = build_router(AppState {
        config,
        db: pool,
    });
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    tracing::info!("CiteSeek berjalan di http://{bind_addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

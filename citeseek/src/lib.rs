// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! CiteSeek library entry point. Desktop shells (Tauri) call [`start_server`]
//! and receive the active URL plus a handle to shut the server down cleanly.
mod ai;
mod answer;
mod api;
mod arxiv;
pub mod capabilities;
mod chat;
mod collections;
mod compare;
pub mod config;
mod crossref;
mod db;
mod doaj;
pub mod oai_pmh;
mod embedding_provider;
mod embeddings;
mod errors;
mod europe_pmc;
mod export;
mod history;
mod index_meta;
mod ingestion;
mod llm;
pub mod mcp;
mod model_download;
mod models;
mod native_embedding;
mod openalex;
mod papers;
pub mod paths;
mod prompts;
mod provider_options;
mod pubmed;
mod query_lang;
pub mod relation;
mod search;
mod semantic_scholar;
mod sessions;
mod source_config;
mod source_error;
mod source_http;
mod source_log;
mod source_settings;
pub mod static_files;
mod store;
mod vector;
mod workspace;
mod xml;

pub use config::Config;
pub use errors::AppError;

pub const ENGINE_SIGNATURE: &str = "gibrandevlab-citeseek-agpl3-2026";

#[cfg(test)]
mod e2e_tests;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arxiv::ArxivClient;
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router, response::Html};
use crossref::CrossrefClient;
use doaj::DoajClient;
use embeddings::EmbeddingClient;
use errors::AppError as Error;
use europe_pmc::EuropePmcClient;
use ingestion::PdfConverter;
use llm::LlmClient;
use openalex::OpenAlexClient;
use pubmed::PubMedClient;
use semantic_scholar::SemanticScholarClient;
use source_settings::SourceRuntime;
use sqlx::SqlitePool;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: SqlitePool,
    pub openalex: OpenAlexClient,
    pub crossref: CrossrefClient,
    pub semantic_scholar: SemanticScholarClient,
    pub arxiv: ArxivClient,
    pub pubmed: PubMedClient,
    pub europe_pmc: EuropePmcClient,
    pub doaj: DoajClient,
    pub llm: LlmClient,
    pub embed: EmbeddingClient,
    pub models: model_download::ModelManager,
    pub converter: PdfConverter,
    pub http: reqwest::Client,
    /// Hot-reloadable source keys/email/toggles shared by every client.
    pub source_runtime: Arc<SourceRuntime>,
}

impl AppState {
    pub fn from_config(config: Config, db: SqlitePool) -> Result<Self, Error> {
        std::fs::create_dir_all(&config.data_dir)?;
        let log_dir = std::path::Path::new(&config.data_dir).join("logs");
        source_log::init_log_dir(log_dir);
        let source_runtime = Arc::new(SourceRuntime::new(
            source_settings::SourceSettings::from_config(&config),
        ));
        let openalex = OpenAlexClient::new(
            &config.openalex_base_url,
            &config.openalex_api_key,
            &config.contact_email,
        )?
        .with_runtime(source_runtime.clone());
        let crossref = CrossrefClient::new(&config.crossref_base_url, &config.contact_email)?
            .with_runtime(source_runtime.clone());
        let semantic_scholar = SemanticScholarClient::new(
            &config.semantic_scholar_base_url,
            &config.semantic_scholar_api_key,
            &config.contact_email,
        )?
        .with_runtime(source_runtime.clone());
        let arxiv = ArxivClient::new(&config.arxiv_base_url, &config.contact_email)?;
        let pubmed = PubMedClient::new(
            &config.pubmed_base_url,
            &config.ncbi_api_key,
            &config.contact_email,
        )?
        .with_runtime(source_runtime.clone());
        let europe_pmc = EuropePmcClient::new(&config.europe_pmc_base_url, &config.contact_email)?;
        let doaj = DoajClient::new(&config.doaj_base_url, &config.contact_email)?;
        let llm = LlmClient::from_config(&config)?.with_db_pool(db.clone());
        let embed = EmbeddingClient::from_config(&config)?.with_db_pool(db.clone());
        let models = model_download::ModelManager::default();
        let converter = PdfConverter::new(config.python_bin.clone());
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .user_agent(source_http::user_agent(&config.contact_email))
            .build()
            .map_err(|err| Error::Internal(format!("gagal membuat HTTP client: {err}")))?;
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
            models,
            converter,
            http,
            source_runtime,
        })
    }

    /// Re-apply hot-reloadable source settings to all clients.
    pub fn refresh_source_clients(&self) {
        self.openalex.refresh_limits();
        self.crossref.refresh_limits();
        self.semantic_scholar.refresh_limits();
        self.pubmed.refresh_limits();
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

async fn relation_page() -> Html<&'static str> {
    Html(include_str!("../static/hubungan.html"))
}

async fn settings_page() -> Html<&'static str> {
    Html(include_str!("../static/settings.html"))
}

async fn logo() -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "image/webp")],
        include_bytes!("../static/assets/logo.webp").as_slice(),
    )
}

async fn health(
    State(state): State<AppState>,
) -> Result<Json<capabilities::system::SystemHealthOutput>, capabilities::CapError> {
    use capabilities::{CapContext, Capability, EmptyInput, system::SystemHealth};

    let ctx = CapContext::from(&state);
    Ok(Json(SystemHealth::run(&ctx, EmptyInput {}).await?))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/chat", get(chat_page))
        .route("/koleksi", get(collections_page))
        .route("/riwayat", get(history_page))
        .route("/hubungan", get(relation_page))
        .route("/pengaturan-ai", get(settings_page))
        .route("/logo.png", get(logo))
        .route("/api/health", get(health))
        .route(
            "/api/settings/workspace",
            get(api::get_workspace_settings).put(api::update_workspace_settings),
        )
        .route(
            "/api/source-settings",
            get(source_settings::get_source_settings).put(source_settings::update_source_settings),
        )
        .route(
            "/api/source-settings/test/{source}",
            post(source_settings::test_connection),
        )
        .route("/api/source-limits", get(source_settings::source_limits))
        .route("/api/source-logs", get(source_settings::export_logs))
        .route("/api/sources/jurnal-bsi/status", get(api::jurnal_bsi_status))
        .route("/api/sources/jurnal-bsi/sync", post(api::jurnal_bsi_sync))
        .route("/api/search", post(api::start_search))
        .route("/api/search/stream", post(api::start_search_stream))
        .route("/api/relation", post(api::start_relation))
        .route("/api/relation/save-bundle", post(api::save_relation_bundle))
        .route("/api/collections/{id}/relation-bundle", get(api::get_collection_relation_bundle))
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
        .route("/api/collections/{id}/compare", post(api::start_compare))
        .route("/api/chat", post(api::start_chat))
        .route("/api/history", get(api::list_history))
        .route("/api/sessions", get(api::list_sessions))
        .route(
            "/api/sessions/{id}",
            get(api::get_session)
                .delete(api::delete_session)
                .patch(api::rename_session),
        )
        .route(
            "/api/export/citations",
            get(api::export_citations).post(api::export_citations_json),
        )
        .route("/api/papers/{id}/pdf", get(api::get_paper_pdf))
        .route(
            "/api/collections/{collection_id}/documents/{doc_id}/pdf",
            get(api::get_collection_paper_pdf),
        )
        .route(
            "/static/pdfjs/web/viewer.html",
            get(static_files::serve_viewer),
        )
        .route("/static/{*path}", get(static_files::serve_static))
        .merge(ai::routes())
        .merge(model_download::routes())
        .layer(DefaultBodyLimit::max(60 * 1024 * 1024))
        .with_state(state)
}

/// Options for [`start_server`]. The bind address is always `127.0.0.1`.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// Explicit data directory. When `None`, `DATA_DIR` or the OS default is
    /// used (see [`paths::resolve_data_dir`]).
    pub data_dir: Option<PathBuf>,
    /// External static/resource directory (Tauri `bundle.resources`). When
    /// `None`, `CITESEEK_STATIC_DIR`, bundled resources near the executable,
    /// and (with the `embed-static` feature) embedded assets are used.
    pub static_dir: Option<PathBuf>,
    /// Preferred loopback port. Falls back to an OS-assigned free port when
    /// the preferred port is already in use.
    pub port: u16,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            data_dir: None,
            static_dir: None,
            port: 8787,
        }
    }
}

/// Running CiteSeek server. Holds the active URL and a graceful shutdown handle.
pub struct ServerHandle {
    url: String,
    addr: SocketAddr,
    shutdown_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<anyhow::Result<()>>>>,
}

impl ServerHandle {
    /// Active server URL, e.g. `http://127.0.0.1:54321`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Active loopback socket address.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Signal graceful shutdown and wait for the server task to finish.
    pub async fn shutdown(&self) -> anyhow::Result<()> {
        if let Some(tx) = self
            .shutdown_tx
            .lock()
            .expect("shutdown mutex poisoned")
            .take()
        {
            let _ = tx.send(());
        }
        let task = self.task.lock().await.take();
        if let Some(task) = task {
            task.await??;
        }
        Ok(())
    }

    /// Wait until the server stops on its own (or via [`Self::shutdown`]).
    pub async fn wait(&self) -> anyhow::Result<()> {
        let task = self.task.lock().await.take();
        if let Some(task) = task {
            task.await??;
        }
        Ok(())
    }
}

/// Resolve the data directory, open the database, and build the shared
/// [`AppState`] without starting the HTTP server. Used by both the web/desktop
/// entry point and the headless MCP mode (`citeseek --mcp`).
pub async fn init_state(mut config: Config, options: ServerOptions) -> anyhow::Result<AppState> {
    let data_dir = paths::resolve_data_dir(options.data_dir.as_deref())?;
    config.data_dir = data_dir.to_string_lossy().to_string();
    if let Some(static_dir) = options.static_dir {
        static_files::set_static_dir(static_dir);
    }

    let database_path = data_dir.join("citeseek.db");
    let pool = db::init_db(&database_path).await?;
    let state = AppState::from_config(config, pool.clone())?;
    let base = state.source_runtime.snapshot();
    let loaded = source_settings::load_from_db(&pool, &base).await;
    state.source_runtime.replace(loaded);
    state.refresh_source_clients();
    Ok(state)
}

/// Start the CiteSeek HTTP server on `127.0.0.1` and return its URL and
/// shutdown handle. This never opens a browser; the CLI `--browser` flag does
/// that itself. Never binds a non-loopback address.
pub async fn start_server(config: Config, options: ServerOptions) -> anyhow::Result<ServerHandle> {
    let port = options.port;
    let app = build_router(init_state(config, options).await?);

    let preferred = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = match tokio::net::TcpListener::bind(preferred).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            tracing::warn!(%preferred, "port sedang digunakan; memilih port lokal kosong");
            tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?
        }
        Err(error) => return Err(error.into()),
    };
    let addr = listener.local_addr()?;
    let url = format!("http://127.0.0.1:{}", addr.port());
    tracing::info!(
        engine_signature = ENGINE_SIGNATURE,
        "CiteSeek berjalan di {url}"
    );

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await?;
        Ok::<(), anyhow::Error>(())
    });

    Ok(ServerHandle {
        url,
        addr,
        shutdown_tx: Mutex::new(Some(shutdown_tx)),
        task: tokio::sync::Mutex::new(Some(task)),
    })
}

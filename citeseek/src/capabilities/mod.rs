// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Centralized capability registry.
//!
//! Each application operation is defined once as a [`Capability`] with typed
//! `Input`/`Output` (serde + JSON Schema via `schemars`), explicit metadata
//! (`read_only`, `destructive`, `expose_mcp`, `internal`), and a single async
//! `run` implementation. HTTP handlers (and future MCP adapters) call into this
//! registry instead of duplicating business logic.

pub mod ai;
pub mod chat;
pub mod collections;
pub mod embedding;
pub mod export;
pub mod history;
pub mod jobs;
pub mod papers;
pub mod relation;
pub mod search;
pub mod sessions;
pub mod settings;
pub mod system;

use std::future::Future;
use std::pin::Pin;

use async_trait::async_trait;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::AppState;
use crate::config::Config;
use crate::embeddings::EmbeddingClient;
use crate::errors::AppError;
use crate::model_download::ModelManager;

#[derive(Debug, thiserror::Error)]
pub enum CapError {
    #[error("capability tidak ditemukan: {0}")]
    UnknownCapability(String),
    #[error("input capability tidak valid: {0}")]
    InvalidInput(String),
    #[error(transparent)]
    App(#[from] AppError),
}

impl CapError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::App(AppError::BadRequest(msg.into()))
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::App(AppError::NotFound(msg.into()))
    }

    pub fn invalid_response(msg: impl Into<String>) -> Self {
        Self::App(AppError::InvalidResponse(msg.into()))
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::App(AppError::Internal(msg.into()))
    }
}

impl From<sqlx::Error> for CapError {
    fn from(err: sqlx::Error) -> Self {
        Self::App(AppError::Database(err))
    }
}

impl IntoResponse for CapError {
    fn into_response(self) -> Response {
        match self {
            CapError::UnknownCapability(name) => (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": format!("capability tidak ditemukan: {name}") })),
            )
                .into_response(),
            CapError::InvalidInput(msg) => (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("input tidak valid: {msg}") })),
            )
                .into_response(),
            CapError::App(err) => err.into_response(),
        }
    }
}

/// Shared execution context passed to every capability.
#[derive(Clone)]
pub struct CapContext {
    state: AppState,
}

impl CapContext {
    pub fn new(state: AppState) -> Self {
        Self { state }
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub fn db(&self) -> &SqlitePool {
        &self.state.db
    }

    pub fn config(&self) -> &Config {
        &self.state.config
    }

    pub fn embed(&self) -> &EmbeddingClient {
        &self.state.embed
    }

    pub fn models(&self) -> &ModelManager {
        &self.state.models
    }
}

impl From<AppState> for CapContext {
    fn from(state: AppState) -> Self {
        Self::new(state)
    }
}

impl From<&AppState> for CapContext {
    fn from(state: &AppState) -> Self {
        Self::new(state.clone())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EmptyInput {}

#[async_trait]
pub trait Capability: Send + Sync + 'static {
    type Input: DeserializeOwned + JsonSchema + Send;
    type Output: Serialize + JsonSchema + Send;

    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    const READ_ONLY: bool;
    const DESTRUCTIVE: bool;
    const EXPOSE_MCP: Option<bool>;
    const INTERNAL: Option<bool>;

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError>;
}

#[derive(Debug, Clone, Serialize)]
pub struct CapabilityDescriptor {
    pub name: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    pub destructive: bool,
    pub expose_mcp: Option<bool>,
    pub internal: Option<bool>,
    pub input_schema: Value,
    pub output_schema: Value,
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type InvokeFn = for<'a> fn(&'a CapContext, Value) -> BoxFuture<'a, Result<Value, CapError>>;
type DescriptorFn = fn() -> CapabilityDescriptor;

struct RegisteredCapability {
    name: &'static str,
    descriptor: DescriptorFn,
    invoke: InvokeFn,
}

fn entry<C: Capability>() -> RegisteredCapability {
    RegisteredCapability {
        name: C::NAME,
        descriptor: || CapabilityDescriptor {
            name: C::NAME,
            description: C::DESCRIPTION,
            read_only: C::READ_ONLY,
            destructive: C::DESTRUCTIVE,
            expose_mcp: C::EXPOSE_MCP,
            internal: C::INTERNAL,
            input_schema: Value::from(schemars::schema_for!(C::Input)),
            output_schema: Value::from(schemars::schema_for!(C::Output)),
        },
        invoke: |ctx, raw| {
            Box::pin(async move {
                let normalized = if raw.is_null() { json!({}) } else { raw };
                let input: C::Input = serde_json::from_value(normalized)
                    .map_err(|err| CapError::InvalidInput(err.to_string()))?;
                let output = C::run(ctx, input).await?;
                serde_json::to_value(output).map_err(|err| CapError::App(AppError::from(err)))
            })
        },
    }
}

/// Single source of truth for every registered capability.
fn registry() -> Vec<RegisteredCapability> {
    vec![
        entry::<search::SearchStart>(),
        entry::<relation::RelationStart>(),
        entry::<embedding::EmbeddingStatus>(),
        entry::<embedding::EmbeddingProviderGet>(),
        entry::<embedding::EmbeddingProviderSet>(),
        entry::<embedding::EmbeddingModelDownload>(),
        entry::<embedding::EmbeddingModelCancel>(),
        entry::<embedding::EmbeddingModelActivate>(),
        entry::<embedding::EmbeddingModelDelete>(),
        entry::<embedding::EmbeddingOllamaDetect>(),
        entry::<embedding::EmbeddingIndexRebuild>(),
        entry::<system::SystemHealth>(),
        entry::<jobs::JobsGet>(),
        entry::<settings::SettingsWorkspaceGet>(),
        entry::<settings::SettingsWorkspaceUpdate>(),
        entry::<collections::CollectionsList>(),
        entry::<collections::CollectionsCreate>(),
        entry::<collections::CollectionsRename>(),
        entry::<collections::CollectionsDelete>(),
        entry::<collections::CollectionsPapersList>(),
        entry::<collections::CollectionsPapersSave>(),
        entry::<collections::CollectionsPapersRemove>(),
        entry::<collections::CollectionsPapersUpload>(),
        entry::<collections::CollectionsCompare>(),
        entry::<chat::ChatStart>(),
        entry::<history::HistoryList>(),
        entry::<sessions::SessionsList>(),
        entry::<sessions::SessionsGet>(),
        entry::<sessions::SessionsDelete>(),
        entry::<sessions::SessionsRename>(),
        entry::<export::ExportCitations>(),
        entry::<papers::PapersPdfGet>(),
        entry::<papers::CollectionsPapersPdfGet>(),
        entry::<ai::AiProvidersList>(),
        entry::<ai::AiProvidersCreate>(),
        entry::<ai::AiProvidersUpdate>(),
        entry::<ai::AiProvidersDelete>(),
        entry::<ai::AiKeysAdd>(),
        entry::<ai::AiKeysUpdate>(),
        entry::<ai::AiKeysDelete>(),
        entry::<ai::AiTest>(),
    ]
}

pub fn all() -> Vec<CapabilityDescriptor> {
    registry().into_iter().map(|item| (item.descriptor)()).collect()
}

pub async fn invoke(ctx: &CapContext, name: &str, input: Value) -> Result<Value, CapError> {
    let reg = registry()
        .into_iter()
        .find(|item| item.name == name)
        .ok_or_else(|| CapError::UnknownCapability(name.to_string()))?;
    (reg.invoke)(ctx, input).await
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    use super::*;
    use crate::config::Config;

    async fn test_state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_string_lossy().to_string();
        let config = Config::from_lookup(|key| match key {
            "DATA_DIR" => Some(data_dir.clone()),
            _ => None,
        });
        let pool = crate::db::test_pool().await.unwrap();
        let state = AppState::from_config(config, pool).unwrap();
        (dir, state)
    }

    #[test]
    fn all_capabilities_have_valid_descriptions_and_json_schemas() {
        let caps = all();
        assert!(!caps.is_empty(), "registry must not be empty");

        let mut names = HashSet::new();
        for cap in caps {
            assert!(
                names.insert(cap.name),
                "duplicate capability name: {}",
                cap.name
            );
            assert!(
                !cap.description.trim().is_empty(),
                "capability '{}' must have a non-empty description",
                cap.name
            );
            for (kind, schema) in [
                ("input", &cap.input_schema),
                ("output", &cap.output_schema),
            ] {
                let obj = schema.as_object().unwrap_or_else(|| {
                    panic!("capability '{}' {kind}_schema must be a JSON object", cap.name)
                });
                assert!(
                    obj.contains_key("$schema")
                        || obj.contains_key("type")
                        || obj.contains_key("properties"),
                    "capability '{}' {kind}_schema is not a valid JSON Schema: {schema}",
                    cap.name
                );
            }
        }
    }

    #[test]
    fn every_capability_explicitly_declares_expose_mcp_or_internal() {
        for cap in all() {
            let exposed = cap.expose_mcp == Some(true);
            let internal = cap.internal == Some(true);
            assert!(
                exposed ^ internal,
                "capability '{}' must explicitly set either expose_mcp = true or internal = true (got expose_mcp={:?}, internal={:?})",
                cap.name,
                cap.expose_mcp,
                cap.internal
            );
        }
    }

    #[tokio::test]
    async fn invoke_read_only_matches_http_endpoint() {
        let (_dir, state) = test_state().await;
        let ctx = CapContext::from(&state);
        let via_invoke = invoke(&ctx, "embedding.provider.get", json!({}))
            .await
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = crate::build_router(state);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let resp = reqwest::get(format!("http://{addr}/api/embedding/provider"))
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let via_http: Value = resp.json().await.unwrap();
        server.abort();

        assert_eq!(via_invoke, via_http);
    }

    #[tokio::test]
    async fn cap_error_maps_to_expected_http_status() {
        assert_eq!(
            CapError::UnknownCapability("missing".into())
                .into_response()
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            CapError::InvalidInput("bad".into())
                .into_response()
                .status(),
            StatusCode::BAD_REQUEST
        );

        let (_dir, state) = test_state().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = crate::build_router(state);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let client = reqwest::Client::new();
        let search_resp = client
            .post(format!("http://{addr}/api/search"))
            .json(&json!({ "question": "   " }))
            .send()
            .await
            .unwrap();
        assert_eq!(search_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let search_body: Value = search_resp.json().await.unwrap();
        assert!(search_body["error"].as_str().is_some());

        let provider_resp = client
            .put(format!("http://{addr}/api/embedding/provider"))
            .json(&json!({ "provider": "invalid-provider" }))
            .send()
            .await
            .unwrap();
        assert_eq!(provider_resp.status(), reqwest::StatusCode::BAD_REQUEST);
        let provider_body: Value = provider_resp.json().await.unwrap();
        assert!(provider_body["error"].as_str().is_some());

        server.abort();
    }
}

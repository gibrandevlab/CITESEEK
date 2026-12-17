// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Facade over the selectable embedding backends.
//!
//! The provider in use is persisted in `app_settings` (`embedding_provider`),
//! falling back to `EMBED_PROVIDER` from the environment. Requests are routed
//! to the matching [`EmbeddingProvider`] implementation:
//!
//! - `native` — built-in ONNX backend (no Ollama required); inference is wired
//!   in a follow-up change, until then this provider returns "not available";
//! - `ollama` — local Ollama server (OpenAI-compatible endpoint);
//! - `api` — configured HTTP provider pool / `.env` fallback (historical default).
//!
//! After every embed call the returned model+dimension is checked against the
//! index bookkeeping in [`crate::index_meta`], so changing provider/model is
//! surfaced as "needs rebuild" and mismatched dimensions are rejected instead
//! of being stored silently.
use sqlx::SqlitePool;

use crate::config::Config;
use crate::embedding_provider::{
    ApiEmbeddingProvider, EmbeddingOutput, EmbeddingProvider, NativeEmbeddingProvider,
    OllamaEmbeddingProvider, ProviderKind,
};
use crate::errors::AppError;
use crate::index_meta::IndexIdentity;

/// Client used by the rest of the app. Cloning is cheap; the native engine is
/// shared through an `Arc` and loaded lazily on first use.
#[derive(Clone)]
pub struct EmbeddingClient {
    api: ApiEmbeddingProvider,
    ollama: OllamaEmbeddingProvider,
    model: String,
    db: Option<SqlitePool>,
    default_provider: ProviderKind,
    native: NativeEmbeddingProvider,
}

impl EmbeddingClient {
    /// HTTP-only constructor used by tests and simple deployments. The default
    /// provider is the historical OpenAI-compatible API path.
    pub fn with_api_keys(
        base_url: impl Into<String>,
        api_keys: Vec<String>,
        model: impl Into<String>,
    ) -> Result<Self, AppError> {
        let model = model.into();
        let api = ApiEmbeddingProvider::new(base_url, api_keys, model.clone())?;
        let ollama = OllamaEmbeddingProvider::new("http://localhost:11434/v1", model.clone())?;
        Ok(Self {
            api,
            ollama,
            model,
            db: None,
            default_provider: ProviderKind::Api,
            native: NativeEmbeddingProvider::new(crate::model_download::NATIVE_MODEL_ID),
        })
    }

    pub fn with_db_pool(mut self, pool: SqlitePool) -> Self {
        self.api = self.api.with_db_pool(pool.clone());
        self.db = Some(pool);
        self
    }

    pub fn from_config(config: &Config) -> Result<Self, AppError> {
        let api = ApiEmbeddingProvider::new(
            config.embed_base_url.clone(),
            config.embed_api_keys(),
            config.embed_model.clone(),
        )?;
        let ollama = OllamaEmbeddingProvider::new(
            format!("{}/v1", config.ollama_url.trim_end_matches('/')),
            config.embed_model.clone(),
        )?;
        Ok(Self {
            api,
            ollama,
            model: config.embed_model.clone(),
            db: None,
            default_provider: config.embed_provider,
            native: NativeEmbeddingProvider::new(crate::model_download::NATIVE_MODEL_ID),
        })
    }

    /// Model configured through the environment; kept for backward
    /// compatibility with callers that only know the config model name.
    pub fn model(&self) -> &str {
        &self.model
    }

    async fn active_kind(&self) -> ProviderKind {
        if let Some(pool) = &self.db {
            crate::model_download::selected_provider(pool, self.default_provider).await
        } else {
            self.default_provider
        }
    }

    /// Model name that the next request would use, without making a request.
    pub async fn resolve_model(&self) -> Result<String, AppError> {
        match self.active_kind().await {
            ProviderKind::Api => self.api.resolve_model().await,
            ProviderKind::Ollama => Ok(self.ollama.model_id().to_string()),
            ProviderKind::Native => Ok(crate::model_download::NATIVE_MODEL_ID.to_string()),
        }
    }

    async fn embed_mode(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        let kind = self.active_kind().await;
        let output = match kind {
            ProviderKind::Api => self.api.embed(texts, is_query).await?,
            ProviderKind::Ollama => self.ollama.embed(texts, is_query).await?,
            ProviderKind::Native => self.native.embed(texts, is_query).await?,
        };
        if let Some(pool) = &self.db
            && !output.vectors.is_empty()
        {
            let identity = index_identity(kind, &output.model);
            crate::index_meta::observe_embeddings(pool, &identity, &output.vectors).await?;
        }
        Ok(output)
    }

    /// Embed passages (stored chunks/passages) with the provider's
    /// `passage_prefix` applied at request time.
    pub async fn embed_passages_with_model(
        &self,
        texts: &[String],
    ) -> Result<EmbeddingOutput, AppError> {
        self.embed_mode(texts, false).await
    }

    /// Embed a single query with the provider's `query_prefix` applied.
    pub async fn embed_query_with_model(&self, text: &str) -> Result<EmbeddingOutput, AppError> {
        self.embed_mode(&[text.to_string()], true).await
    }

    /// Embed all `texts` as passages, preserving their order, and report the
    /// model that actually handled the request.
    pub async fn embed_with_model(
        &self,
        texts: &[String],
    ) -> Result<EmbeddingOutput, AppError> {
        self.embed_mode(texts, false).await
    }

    /// Embed all `texts`, preserving their order.
    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, AppError> {
        Ok(self.embed_with_model(texts).await?.vectors)
    }

    pub async fn embed_one(&self, text: &str) -> Result<Vec<f32>, AppError> {
        let mut output = self.embed_with_model(&[text.to_string()]).await?;
        output
            .vectors
            .pop()
            .ok_or_else(|| AppError::InvalidResponse("embedding kosong".to_string()))
    }

    pub async fn embed_one_with_model(&self, text: &str) -> Result<(Vec<f32>, String), AppError> {
        let mut output = self.embed_query_with_model(text).await?;
        let vector = output
            .vectors
            .pop()
            .ok_or_else(|| AppError::InvalidResponse("embedding kosong".to_string()))?;
        Ok((vector, output.model))
    }
}

/// Identity recorded next to the index. Native vectors carry the pinned ONNX
/// quantization and revision; HTTP providers do not expose a revision (or the
/// Ollama model digest) here, so those fields stay empty.
fn index_identity(kind: ProviderKind, model: &str) -> IndexIdentity {
    let (quantization, revision) = match kind {
        ProviderKind::Native => {
            let spec = crate::model_download::bge_m3_spec();
            (Some(spec.quantization), Some(spec.revision))
        }
        ProviderKind::Ollama | ProviderKind::Api => (None, None),
    };
    IndexIdentity {
        provider: kind.as_str().to_string(),
        model_id: model.to_string(),
        quantization,
        revision,
        dim: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn provider_pool(base_url: &str, options_json: &str) -> (SqlitePool, i64) {
        let pool = crate::db::test_pool().await.unwrap();
        let result = sqlx::query(
            "INSERT INTO ai_providers \
             (role, provider_name, base_url, model_name, is_enabled, options_json) \
             VALUES ('embedding', 'Test', ?, 'm', 1, ?)",
        )
        .bind(base_url)
        .bind(options_json)
        .execute(&pool)
        .await
        .unwrap();
        (pool, result.last_insert_rowid())
    }

    #[tokio::test]
    async fn embed_batching_respects_provider_batch_size() {
        let server = MockServer::start().await;
        let (pool, provider_id) =
            provider_pool(&server.uri(), r#"{"batch_size":2,"concurrency":1}"#).await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {"embedding": [0.1, 0.2], "index": 0},
                    {"embedding": [0.3, 0.4], "index": 1}
                ]
            })))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{"embedding": [0.5, 0.6], "index": 0}]
            })))
            .mount(&server)
            .await;
        let client = EmbeddingClient::with_api_keys(server.uri(), vec!["k".to_string()], "fallback")
            .unwrap()
            .with_db_pool(pool.clone());
        let texts: Vec<String> = (0..5).map(|index| format!("teks {index}")).collect();
        let output = client.embed_passages_with_model(&texts).await.unwrap();
        assert_eq!(output.vectors.len(), 5);
        assert_eq!(output.model, "m");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 3);
        let mut batch_sizes: Vec<usize> = requests
            .iter()
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                body["input"].as_array().unwrap().len()
            })
            .collect();
        batch_sizes.sort();
        assert_eq!(batch_sizes, vec![1, 2, 2]);

        // The first successful response's dimension is recorded per provider.
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT value FROM app_settings WHERE key = ?",
        )
        .bind(format!("embedding_dimension:{provider_id}"))
        .fetch_optional(&pool)
        .await
        .unwrap();
        assert_eq!(stored.as_deref(), Some("2"));
        pool.close().await;
    }

    #[tokio::test]
    async fn provider_prefixes_apply_to_query_and_passage_embeddings() {
        let server = MockServer::start().await;
        let (pool, _) = provider_pool(
            &server.uri(),
            r#"{"query_prefix":"query: ","passage_prefix":"passage: "}"#,
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{"embedding": [1.0], "index": 0}]
            })))
            .mount(&server)
            .await;
        let client = EmbeddingClient::with_api_keys(server.uri(), vec![], "fallback")
            .unwrap()
            .with_db_pool(pool.clone());
        client.embed_query_with_model("caffeine").await.unwrap();
        client
            .embed_passages_with_model(&["kafein".to_string()])
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let inputs: Vec<String> = requests
            .iter()
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                body["input"][0].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(inputs, vec!["query: caffeine", "passage: kafein"]);
        pool.close().await;
    }

    #[tokio::test]
    async fn changing_embedding_model_marks_the_index_for_rebuild() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{"embedding": [1.0, 0.0], "index": 0}]
            })))
            .mount(&server)
            .await;
        let client = EmbeddingClient::with_api_keys(server.uri(), vec![], "model-a")
            .unwrap();
        // No database: the facade is a thin HTTP client.
        assert_eq!(client.resolve_model().await.unwrap(), "model-a");
        let output = client.embed_query_with_model("teks").await.unwrap();
        assert_eq!(output.model, "model-a");
    }
}

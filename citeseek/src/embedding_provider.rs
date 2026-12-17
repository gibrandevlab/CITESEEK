// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Embedding backends behind one trait.
//!
//! - [`ProviderKind::Native`] is the built-in ONNX backend. Inference is wired
//!   in a separate change; until then [`NativeEmbeddingProvider`] returns a
//!   clear "not available" error.
//! - [`ProviderKind::Ollama`] talks to a local Ollama server using the same
//!   OpenAI-compatible `/embeddings` request the app has always used.
//! - [`ProviderKind::Api`] is the historical behaviour: the configured
//!   `ai_providers` pool (or the `.env` fallback) served over HTTP.
//!
//! Every provider returns vectors together with the model name that produced
//! them. That name is stored next to the vectors, so switching provider/model
//! never silently mixes embeddings from different models.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::errors::AppError;
use crate::provider_options::{self, EmbeddingOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    Native,
    Ollama,
    Api,
}

impl ProviderKind {
    pub const ALL: [ProviderKind; 3] = [
        ProviderKind::Native,
        ProviderKind::Ollama,
        ProviderKind::Api,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Native => "native",
            ProviderKind::Ollama => "ollama",
            ProviderKind::Api => "api",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "native" | "local" | "builtin" => Some(ProviderKind::Native),
            "ollama" => Some(ProviderKind::Ollama),
            "api" | "openai" | "http" => Some(ProviderKind::Api),
            _ => None,
        }
    }
}

impl std::fmt::Display for ProviderKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct EmbeddingOutput {
    pub vectors: Vec<Vec<f32>>,
    /// Model name actually used for the request. For the native provider this
    /// is the GGUF model id (`bge-m3`), which deliberately matches the name
    /// Ollama reports so an existing index stays valid.
    pub model: String,
}

/// One embedding backend. Implementations are shared across requests and must
/// be safe to call concurrently.
#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    fn model_id(&self) -> &str;

    /// Embed `texts`, preserving order. `is_query` selects the query prefix
    /// where the provider supports prefixes.
    async fn embed(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError>;
}

#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct EmbeddingResponse {
    #[serde(default)]
    data: Vec<EmbeddingDatum>,
}

#[derive(Deserialize)]
struct EmbeddingDatum {
    embedding: Vec<f32>,
    #[serde(default)]
    index: usize,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// HTTP implementation shared by the `api` and `ollama` providers. Inputs are
/// split into batches; batch size, concurrency, timeout, and prefixes come from
/// the active provider's options (defaults: 32, 3, 120s, no prefixes).
#[derive(Clone)]
pub struct HttpEmbeddingProvider {
    http: reqwest::Client,
    base_url: String,
    api_keys: Arc<Vec<String>>,
    next_key: Arc<AtomicUsize>,
    model: String,
    db: Option<SqlitePool>,
    /// `api` may resolve credentials from `ai_providers`; `ollama` always uses
    /// the explicitly configured local endpoint and model.
    use_db_providers: bool,
    kind: ProviderKind,
}

impl HttpEmbeddingProvider {
    pub fn new(
        kind: ProviderKind,
        base_url: impl Into<String>,
        api_keys: Vec<String>,
        model: impl Into<String>,
        use_db_providers: bool,
    ) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(
                provider_options::DEFAULT_EMBEDDING_TIMEOUT_SECS,
            ))
            .user_agent(crate::source_http::USER_AGENT)
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_keys: Arc::new(
                api_keys
                    .into_iter()
                    .map(|key| key.trim().to_string())
                    .filter(|key| !key.is_empty())
                    .collect(),
            ),
            next_key: Arc::new(AtomicUsize::new(0)),
            model: model.into(),
            db: None,
            use_db_providers,
            kind,
        })
    }

    pub fn with_db_pool(mut self, pool: SqlitePool) -> Self {
        if self.use_db_providers {
            self.db = Some(pool);
        }
        self
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    async fn embed_batch(
        &self,
        texts: Vec<String>,
        is_query: bool,
    ) -> Result<(Vec<Vec<f32>>, String), AppError> {
        let candidates = self.request_candidates().await?;
        let mut last_error = "tidak ada provider embedding yang aktif".to_string();
        for candidate in candidates {
            let options = provider_options::embedding_options_from_json(
                candidate.options_json.as_deref(),
            );
            let prefix = if is_query {
                &options.query_prefix
            } else {
                &options.passage_prefix
            };
            let prefixed: Vec<String> = texts
                .iter()
                .map(|text| format!("{prefix}{text}"))
                .collect();
            let request = EmbeddingRequest {
                model: &candidate.model_name,
                input: &prefixed,
            };
            let url = format!(
                "{}/embeddings",
                candidate.base_url.trim_end_matches('/')
            );
            let mut builder = self
                .http
                .post(&url)
                .timeout(Duration::from_secs(options.timeout_secs))
                .json(&request);
            if !candidate.api_key.is_empty() {
                builder = builder.bearer_auth(&candidate.api_key);
            }
            let response = builder.send().await;
            if let (Some(pool), true) = (&self.db, self.use_db_providers) {
                if let Err(err) = crate::ai::mark_key_used(pool, &candidate).await {
                    tracing::warn!(error = %err, "gagal memperbarui waktu pakai API key");
                }
            }
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    last_error = format!(
                        "provider embedding {} tidak dapat dihubungi: {error}",
                        candidate.provider_name
                    );
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                last_error = format!(
                    "provider embedding {} HTTP {status}: {}",
                    candidate.provider_name,
                    truncate_chars(&body, 300)
                );
                continue;
            }
            let mut parsed = match response.json::<EmbeddingResponse>().await {
                Ok(parsed) => parsed,
                Err(error) => {
                    last_error = format!("JSON embedding tidak valid: {error}");
                    continue;
                }
            };
            if parsed.data.len() != prefixed.len() {
                last_error = format!(
                    "jumlah embedding {} tidak cocok dengan jumlah input {}",
                    parsed.data.len(),
                    prefixed.len()
                );
                continue;
            }
            parsed.data.sort_by_key(|datum| datum.index);
            let mut vectors = Vec::with_capacity(parsed.data.len());
            for datum in parsed.data {
                if datum.embedding.is_empty() {
                    last_error = "server embedding mengembalikan vektor kosong".to_string();
                    vectors.clear();
                    break;
                }
                vectors.push(datum.embedding);
            }
            if vectors.len() == prefixed.len() {
                if let (Some(pool), Some(dimension)) = (
                    &self.db,
                    vectors.first().map(|vector| vector.len()),
                ) && candidate.provider_id > 0
                {
                    if let Err(err) = crate::ai::record_embedding_dimension(
                        pool,
                        candidate.provider_id,
                        dimension,
                    )
                    .await
                    {
                        tracing::warn!(error = %err, "gagal mencatat dimensi embedding");
                    }
                }
                return Ok((vectors, candidate.model_name));
            }
        }
        Err(AppError::External(last_error))
    }

    async fn request_candidates(&self) -> Result<Vec<crate::ai::ProviderCredential>, AppError> {
        if self.use_db_providers
            && let Some(pool) = &self.db
        {
            let candidates = crate::ai::claim_credentials(pool, "embedding").await?;
            if !candidates.is_empty() {
                return Ok(candidates);
            }
        }
        let mut keys = Vec::new();
        if self.api_keys.is_empty() {
            keys.push(String::new());
        } else {
            let first = self.next_key.fetch_add(1, Ordering::Relaxed) % self.api_keys.len();
            keys.extend((0..self.api_keys.len()).map(|offset| {
                self.api_keys[(first + offset) % self.api_keys.len()].clone()
            }));
        }
        Ok(keys
            .into_iter()
            .map(|api_key| crate::ai::ProviderCredential {
                key_id: None,
                provider_id: 0,
                provider_name: format!("fallback .env ({})", self.kind),
                base_url: self.base_url.clone(),
                model_name: self.model.clone(),
                api_key,
                options_json: None,
            })
            .collect())
    }

    /// Effective embedding options of the provider that would serve the next
    /// request (or defaults when only the env fallback is configured).
    async fn effective_options(&self) -> EmbeddingOptions {
        if self.use_db_providers
            && let Some(pool) = &self.db
        {
            match crate::ai::active_credentials(pool, "embedding").await {
                Ok(candidates) => {
                    if let Some(first) = candidates.first() {
                        return provider_options::embedding_options_from_json(
                            first.options_json.as_deref(),
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "gagal membaca opsi provider embedding");
                }
            }
        }
        provider_options::embedding_defaults()
    }

    /// Model name that the next request would use, without making a request.
    pub async fn resolve_model(&self) -> Result<String, AppError> {
        if self.use_db_providers
            && let Some(pool) = &self.db
        {
            let candidates = crate::ai::active_credentials(pool, "embedding").await?;
            if let Some(first) = candidates.first() {
                return Ok(first.model_name.clone());
            }
        }
        Ok(self.model.clone())
    }

    async fn embed_mode(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        if texts.is_empty() {
            return Ok(EmbeddingOutput {
                vectors: Vec::new(),
                model: self.resolve_model().await?,
            });
        }
        let options = self.effective_options().await;
        let batches: Vec<Vec<String>> = texts
            .chunks(options.batch_size)
            .map(|chunk| chunk.to_vec())
            .collect();
        let client = self.clone();
        let results: Vec<Result<(Vec<Vec<f32>>, String), AppError>> = stream::iter(batches)
            .map(|batch| {
                let client = client.clone();
                async move { client.embed_batch(batch, is_query).await }
            })
            .buffered(options.concurrency)
            .collect()
            .await;
        let mut vectors = Vec::with_capacity(texts.len());
        let mut model: Option<String> = None;
        for result in results {
            let (batch_vectors, batch_model) = result?;
            if let Some(existing) = &model
                && existing != &batch_model
            {
                return Err(AppError::InvalidResponse(format!(
                    "provider embedding mengembalikan model berbeda dalam satu panggilan: \
                     {existing} dan {batch_model}"
                )));
            }
            model = Some(batch_model);
            vectors.extend(batch_vectors);
        }
        Ok(EmbeddingOutput {
            vectors,
            model: model.unwrap_or_default(),
        })
    }
}

#[async_trait]
impl EmbeddingProvider for HttpEmbeddingProvider {
    fn kind(&self) -> ProviderKind {
        self.kind
    }

    fn model_id(&self) -> &str {
        &self.model
    }

    async fn embed(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        self.embed_mode(texts, is_query).await
    }
}

/// Historical HTTP embedding behaviour: the configured `ai_providers` pool is
/// tried first, then the `.env` fallback (`EMBED_BASE_URL` / `EMBED_API_KEY` /
/// `EMBED_MODEL`). This is what OpenRouter, OpenAI, and an Ollama
/// OpenAI-compatible endpoint used before native support existed.
#[derive(Clone)]
pub struct ApiEmbeddingProvider {
    inner: HttpEmbeddingProvider,
}

impl ApiEmbeddingProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_keys: Vec<String>,
        model: impl Into<String>,
    ) -> Result<Self, AppError> {
        Ok(Self {
            inner: HttpEmbeddingProvider::new(ProviderKind::Api, base_url, api_keys, model, true)?,
        })
    }

    pub fn with_db_pool(mut self, pool: SqlitePool) -> Self {
        self.inner = self.inner.with_db_pool(pool);
        self
    }

    pub async fn resolve_model(&self) -> Result<String, AppError> {
        self.inner.resolve_model().await
    }
}

#[async_trait]
impl EmbeddingProvider for ApiEmbeddingProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Api
    }

    fn model_id(&self) -> &str {
        self.inner.model_id()
    }

    async fn embed(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        self.inner.embed(texts, is_query).await
    }
}

/// Local Ollama through its OpenAI-compatible `/v1/embeddings` endpoint. The
/// request/response format is unchanged from the original app behaviour.
#[derive(Clone)]
pub struct OllamaEmbeddingProvider {
    inner: HttpEmbeddingProvider,
}

impl OllamaEmbeddingProvider {
    pub fn new(
        openai_base_url: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, AppError> {
        Ok(Self {
            inner: HttpEmbeddingProvider::new(
                ProviderKind::Ollama,
                openai_base_url,
                Vec::new(),
                model,
                false,
            )?,
        })
    }
}

#[async_trait]
impl EmbeddingProvider for OllamaEmbeddingProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Ollama
    }

    fn model_id(&self) -> &str {
        self.inner.model_id()
    }

    async fn embed(
        &self,
        texts: &[String],
        is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        self.inner.embed(texts, is_query).await
    }
}

/// Placeholder for the built-in ONNX embedding backend. The model download and
/// index bookkeeping exist, but inference is wired in a follow-up change. Until
/// then selecting `native` fails explicitly instead of silently falling back to
/// another provider.
#[derive(Clone)]
pub struct NativeEmbeddingProvider {
    model: String,
}

impl NativeEmbeddingProvider {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
        }
    }
}

#[async_trait]
impl EmbeddingProvider for NativeEmbeddingProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Native
    }

    fn model_id(&self) -> &str {
        &self.model
    }

    async fn embed(
        &self,
        _texts: &[String],
        _is_query: bool,
    ) -> Result<EmbeddingOutput, AppError> {
        Err(AppError::External(
            "provider embedding native belum tersedia pada build ini".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::ProviderKind;

    #[test]
    fn provider_kind_round_trips_and_accepts_aliases() {
        for kind in ProviderKind::ALL {
            assert_eq!(ProviderKind::parse(kind.as_str()), Some(kind));
            assert_eq!(kind.to_string(), kind.as_str());
        }
        assert_eq!(ProviderKind::parse(" Native "), Some(ProviderKind::Native));
        assert_eq!(ProviderKind::parse("OLLAMA"), Some(ProviderKind::Ollama));
        assert_eq!(ProviderKind::parse("http"), Some(ProviderKind::Api));
        assert_eq!(ProviderKind::parse("unknown"), None);
    }
}

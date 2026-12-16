// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::Semaphore;

use crate::config::Config;
use crate::errors::AppError;

const EMBED_TIMEOUT: Duration = Duration::from_secs(120);
const BATCH_SIZE: usize = 32;
const MAX_CONCURRENCY: usize = 3;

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

#[derive(Debug, Clone)]
pub struct EmbeddingOutput {
    pub vectors: Vec<Vec<f32>>,
    /// Model name actually sent in the embedding request(s).
    pub model: String,
}

/// Client for an OpenAI-compatible `/embeddings` endpoint. Inputs are split
/// into batches and at most three requests run concurrently.
#[derive(Clone)]
pub struct EmbeddingClient {
    http: reqwest::Client,
    base_url: String,
    api_keys: Arc<Vec<String>>,
    next_key: Arc<AtomicUsize>,
    model: String,
    semaphore: Arc<Semaphore>,
    db: Option<SqlitePool>,
}

impl EmbeddingClient {
    pub fn with_api_keys(
        base_url: impl Into<String>,
        api_keys: Vec<String>,
        model: impl Into<String>,
    ) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(EMBED_TIMEOUT)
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
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENCY)),
            db: None,
        })
    }

    pub fn with_db_pool(mut self, pool: SqlitePool) -> Self {
        self.db = Some(pool);
        self
    }

    pub fn from_config(config: &Config) -> Result<Self, AppError> {
        Self::with_api_keys(
            config.embed_base_url.clone(),
            config.embed_api_keys(),
            config.embed_model.clone(),
        )
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    async fn embed_batch(
        &self,
        texts: Vec<String>,
    ) -> Result<(Vec<Vec<f32>>, String), AppError> {
        let permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|err| AppError::Internal(format!("semaphore embedding tertutup: {err}")))?;
        let candidates = self.request_candidates().await?;
        let mut last_error = "tidak ada provider embedding yang aktif".to_string();
        for candidate in candidates {
            let request = EmbeddingRequest {
                model: &candidate.model_name,
                input: &texts,
            };
            let url = format!(
                "{}/embeddings",
                candidate.base_url.trim_end_matches('/')
            );
            let mut builder = self.http.post(&url).json(&request);
            if !candidate.api_key.is_empty() {
                builder = builder.bearer_auth(&candidate.api_key);
            }
            let response = builder.send().await;
            if let Some(pool) = &self.db {
                crate::ai::mark_key_used(pool, &candidate).await?;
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
            if parsed.data.len() != texts.len() {
                last_error = format!(
                    "jumlah embedding {} tidak cocok dengan jumlah input {}",
                    parsed.data.len(),
                    texts.len()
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
            if vectors.len() == texts.len() {
                drop(permit);
                return Ok((vectors, candidate.model_name));
            }
        }
        Err(AppError::External(last_error))
    }

    async fn request_candidates(&self) -> Result<Vec<crate::ai::ProviderCredential>, AppError> {
        if let Some(pool) = &self.db {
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
                provider_name: "fallback .env".to_string(),
                base_url: self.base_url.clone(),
                model_name: self.model.clone(),
                api_key,
            })
            .collect())
    }

    /// Model name that the next request would use, without making a request.
    pub async fn resolve_model(&self) -> Result<String, AppError> {
        if let Some(pool) = &self.db {
            let candidates = crate::ai::active_credentials(pool, "embedding").await?;
            if let Some(first) = candidates.first() {
                return Ok(first.model_name.clone());
            }
        }
        Ok(self.model.clone())
    }

    /// Embed all `texts`, preserving their order, and report the model that
    /// actually handled the request.
    pub async fn embed_with_model(
        &self,
        texts: &[String],
    ) -> Result<EmbeddingOutput, AppError> {
        if texts.is_empty() {
            return Ok(EmbeddingOutput {
                vectors: Vec::new(),
                model: self.resolve_model().await?,
            });
        }
        let batches: Vec<Vec<String>> = texts
            .chunks(BATCH_SIZE)
            .map(|chunk| chunk.to_vec())
            .collect();
        let client = self.clone();
        let results: Vec<Result<(Vec<Vec<f32>>, String), AppError>> = stream::iter(batches)
            .map(|batch| {
                let client = client.clone();
                async move { client.embed_batch(batch).await }
            })
            .buffered(MAX_CONCURRENCY)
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
        let mut output = self.embed_with_model(&[text.to_string()]).await?;
        let vector = output
            .vectors
            .pop()
            .ok_or_else(|| AppError::InvalidResponse("embedding kosong".to_string()))?;
        Ok((vector, output.model))
    }
}

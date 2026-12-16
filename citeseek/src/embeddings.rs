// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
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
        })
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

    fn next_api_key(&self) -> Option<String> {
        if self.api_keys.is_empty() {
            return None;
        }
        let index = self.next_key.fetch_add(1, Ordering::Relaxed) % self.api_keys.len();
        Some(self.api_keys[index].clone())
    }

    async fn embed_batch(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>, AppError> {
        let permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|err| AppError::Internal(format!("semaphore embedding tertutup: {err}")))?;
        let request = EmbeddingRequest {
            model: &self.model,
            input: &texts,
        };
        let url = format!("{}/embeddings", self.base_url);
        let mut builder = self.http.post(&url).json(&request);
        if let Some(key) = self.next_api_key() {
            builder = builder.bearer_auth(key);
        }
        let response = builder
            .send()
            .await
            .map_err(|err| AppError::External(format!("server embedding tidak dapat dihubungi: {err}")))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(AppError::External(format!(
                "embedding HTTP {status}: {}",
                truncate_chars(&body, 300)
            )));
        }
        let mut parsed = response
            .json::<EmbeddingResponse>()
            .await
            .map_err(|err| AppError::InvalidResponse(format!("JSON embedding tidak valid: {err}")))?;
        drop(permit);
        if parsed.data.len() != texts.len() {
            return Err(AppError::InvalidResponse(format!(
                "jumlah embedding {} tidak cocok dengan jumlah input {}",
                parsed.data.len(),
                texts.len()
            )));
        }
        parsed.data.sort_by_key(|datum| datum.index);
        let mut vectors = Vec::with_capacity(parsed.data.len());
        for datum in parsed.data {
            if datum.embedding.is_empty() {
                return Err(AppError::InvalidResponse(
                    "server embedding mengembalikan vektor kosong".to_string(),
                ));
            }
            vectors.push(datum.embedding);
        }
        Ok(vectors)
    }

    /// Embed all `texts`, preserving their order.
    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, AppError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let batches: Vec<Vec<String>> = texts
            .chunks(BATCH_SIZE)
            .map(|chunk| chunk.to_vec())
            .collect();
        let client = self.clone();
        let results: Vec<Result<Vec<Vec<f32>>, AppError>> = stream::iter(batches)
            .map(|batch| {
                let client = client.clone();
                async move { client.embed_batch(batch).await }
            })
            .buffered(MAX_CONCURRENCY)
            .collect()
            .await;
        let mut vectors = Vec::with_capacity(texts.len());
        for result in results {
            vectors.extend(result?);
        }
        Ok(vectors)
    }

    pub async fn embed_one(&self, text: &str) -> Result<Vec<f32>, AppError> {
        let mut vectors = self.embed(&[text.to_string()]).await?;
        vectors
            .pop()
            .ok_or_else(|| AppError::InvalidResponse("embedding kosong".to_string()))
    }
}

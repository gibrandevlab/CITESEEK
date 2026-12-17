// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::config::Config;
use crate::errors::AppError;
use crate::provider_options::{self, EmbeddingOptions};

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
/// into batches; batch size, concurrency, timeout, and prefixes come from the
/// active provider's options (defaults: 32, 3, 120s, no prefixes).
#[derive(Clone)]
pub struct EmbeddingClient {
    http: reqwest::Client,
    base_url: String,
    api_keys: Arc<Vec<String>>,
    next_key: Arc<AtomicUsize>,
    model: String,
    db: Option<SqlitePool>,
}

impl EmbeddingClient {
    pub fn with_api_keys(
        base_url: impl Into<String>,
        api_keys: Vec<String>,
        model: impl Into<String>,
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
                    if let Err(err) =
                        crate::ai::record_embedding_dimension(pool, candidate.provider_id, dimension)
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
                provider_id: 0,
                provider_name: "fallback .env".to_string(),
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
        if let Some(pool) = &self.db {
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
        if let Some(pool) = &self.db {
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
}

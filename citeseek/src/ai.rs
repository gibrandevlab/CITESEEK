// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Json, Router, routing::get};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

use crate::AppState;
use crate::capabilities::ai::{
    AiCreatedIdOutput, AiDeletedOutput, AiKeysAdd, AiKeysAddInput, AiKeysDelete,
    AiKeysDeleteInput, AiKeysUpdate, AiKeysUpdateInput, AiProvidersCreate, AiProvidersDelete,
    AiProvidersDeleteInput, AiProvidersList, AiProvidersListInput, AiProvidersListOutput,
    AiProvidersUpdate, AiProvidersUpdateInput, AiTest, AiUpdatedOutput,
};
use crate::capabilities::{CapContext, CapError, Capability};
use crate::errors::AppError;
use crate::provider_options::{self, RawOptions};

#[derive(Debug, Clone)]
pub struct ProviderCredential {
    pub key_id: Option<i64>,
    pub provider_id: i64,
    pub provider_name: String,
    pub base_url: String,
    pub model_name: String,
    pub api_key: String,
    pub options_json: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RoleQuery {
    role: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProviderInput {
    pub role: String,
    pub provider_name: String,
    pub base_url: String,
    pub model_name: String,
    #[serde(default = "default_enabled")]
    pub is_enabled: bool,
    #[serde(default)]
    pub options: Option<RawOptions>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub key_label: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ProviderPatch {
    pub provider_name: Option<String>,
    pub base_url: Option<String>,
    pub model_name: Option<String>,
    pub is_enabled: Option<bool>,
    #[serde(default)]
    pub options: Option<RawOptions>,
}

#[derive(Debug, Deserialize)]
pub struct KeyInput {
    pub key_label: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_enabled")]
    pub is_active: bool,
}

#[derive(Debug, Deserialize)]
pub struct KeyPatch {
    pub key_label: Option<String>,
    pub api_key: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TestConnectionInput {
    pub provider_id: i64,
    pub key_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ProviderResponse {
    pub id: i64,
    pub role: String,
    pub provider_name: String,
    pub base_url: String,
    pub model_name: String,
    pub is_enabled: bool,
    pub keys: Vec<KeyResponse>,
    /// `{ defaults, effective, overridden }` for this provider's role.
    pub options: Value,
    /// Detected embedding dimension (read-only), `null` until first response.
    pub dimension: Option<i64>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct KeyResponse {
    pub id: i64,
    pub key_label: String,
    pub has_api_key: bool,
    pub is_active: bool,
    pub last_used_at: Option<String>,
}

fn default_enabled() -> bool {
    true
}

pub fn validate_role(role: &str) -> Result<(), AppError> {
    if matches!(role, "llm" | "embedding") {
        Ok(())
    } else {
        Err(AppError::BadRequest(
            "role harus bernilai 'llm' atau 'embedding'".to_string(),
        ))
    }
}

pub fn validate_provider(input: &ProviderInput) -> Result<(), AppError> {
    validate_role(&input.role)?;
    if input.provider_name.trim().is_empty()
        || input.model_name.trim().is_empty()
        || input.base_url.trim().is_empty()
    {
        return Err(AppError::BadRequest(
            "nama provider, base URL, dan model wajib diisi".to_string(),
        ));
    }
    let url = reqwest::Url::parse(input.base_url.trim())
        .map_err(|_| AppError::BadRequest("base URL tidak valid".to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(AppError::BadRequest(
            "base URL harus menggunakan HTTP atau HTTPS".to_string(),
        ));
    }
    if let Some(raw) = &input.options {
        provider_options::validate(input.role.trim(), &provider_options::normalized(raw.clone()))?;
    }
    Ok(())
}

/// Effective options, defaults, and overridden field names for one provider.
pub fn options_payload(role: &str, options_json: Option<&str>) -> Value {
    let raw = options_json
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| serde_json::from_str::<RawOptions>(text).ok())
        .map(provider_options::normalized)
        .unwrap_or_default();
    match role {
        "llm" => json!({
            "defaults": provider_options::llm_defaults(),
            "effective": provider_options::merge_llm(&raw),
            "overridden": provider_options::overridden_llm(&raw),
        }),
        _ => json!({
            "defaults": provider_options::embedding_defaults(),
            "effective": provider_options::merge_embedding(&raw),
            "overridden": provider_options::overridden_embedding(&raw),
        }),
    }
}

const DIMENSION_KEY_PREFIX: &str = "embedding_dimension:";

pub async fn record_embedding_dimension(
    pool: &SqlitePool,
    provider_id: i64,
    dimension: usize,
) -> Result<(), AppError> {
    let key = format!("{DIMENSION_KEY_PREFIX}{provider_id}");
    sqlx::query(
        "INSERT INTO app_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(dimension.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn detected_dimension(pool: &SqlitePool, provider_id: i64) -> Option<i64> {
    let key = format!("{DIMENSION_KEY_PREFIX}{provider_id}");
    sqlx::query_scalar::<_, String>("SELECT value FROM app_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .and_then(|value| value.trim().parse::<i64>().ok())
}

/// Effective LLM options from the first enabled LLM provider, or defaults when
/// only the .env fallback is configured.
pub async fn effective_llm_options(
    pool: &SqlitePool,
) -> Result<provider_options::LlmOptions, AppError> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT options_json FROM ai_providers WHERE role = 'llm' AND is_enabled = 1 \
         ORDER BY id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(provider_options::llm_options_from_json(
        raw.flatten().as_deref(),
    ))
}

pub async fn active_credentials(
    pool: &SqlitePool,
    role: &str,
) -> Result<Vec<ProviderCredential>, AppError> {
    validate_role(role)?;
    let rows = sqlx::query(
        "SELECT p.id AS provider_id, k.id AS key_id, p.provider_name, p.base_url, \
         p.model_name, p.options_json, COALESCE(k.api_key, '') AS api_key, \
         CASE WHEN k.id IS NOT NULL THEN k.last_used_at ELSE s.value END AS effective_last_used \
         FROM ai_providers p \
         LEFT JOIN ai_api_keys k ON k.provider_id = p.id AND k.is_active = 1 \
         LEFT JOIN app_settings s ON s.key = 'provider_last_used:' || p.id \
         WHERE p.role = ? AND p.is_enabled = 1 \
           AND (k.id IS NOT NULL OR NOT EXISTS \
             (SELECT 1 FROM ai_api_keys existing WHERE existing.provider_id = p.id)) \
         ORDER BY (effective_last_used IS NOT NULL), effective_last_used, k.id, p.id",
    )
    .bind(role)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(ProviderCredential {
                key_id: row.try_get("key_id")?,
                provider_id: row.try_get("provider_id")?,
                provider_name: row.try_get("provider_name")?,
                base_url: row.try_get("base_url")?,
                model_name: row.try_get("model_name")?,
                api_key: row.try_get("api_key")?,
                options_json: row.try_get("options_json")?,
            })
        })
        .collect()
}

pub async fn claim_credentials(
    pool: &SqlitePool,
    role: &str,
) -> Result<Vec<ProviderCredential>, AppError> {
    let credentials = active_credentials(pool, role).await?;
    if let Some(first) = credentials.first() {
        mark_key_used(pool, first).await?;
    }
    Ok(credentials)
}

pub async fn mark_key_used(
    pool: &SqlitePool,
    credential: &ProviderCredential,
) -> Result<(), AppError> {
    if let Some(key_id) = credential.key_id {
        sqlx::query(
            "UPDATE ai_api_keys SET last_used_at = \
             strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?",
        )
        .bind(key_id)
        .execute(pool)
        .await?;
    } else if credential.provider_id > 0 {
        let key = format!("provider_last_used:{}", credential.provider_id);
        sqlx::query(
            "INSERT INTO app_settings (key, value) \
             VALUES (?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<RoleQuery>,
) -> Result<Json<AiProvidersListOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        AiProvidersList::run(&ctx, AiProvidersListInput { role: query.role }).await?,
    ))
}

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<ProviderInput>,
) -> Result<(StatusCode, Json<AiCreatedIdOutput>), CapError> {
    let ctx = CapContext::from(&state);
    Ok((
        StatusCode::CREATED,
        Json(AiProvidersCreate::run(&ctx, input).await?),
    ))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(input): Json<ProviderPatch>,
) -> Result<Json<AiUpdatedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        AiProvidersUpdate::run(
            &ctx,
            AiProvidersUpdateInput {
                id,
                provider_name: input.provider_name,
                base_url: input.base_url,
                model_name: input.model_name,
                is_enabled: input.is_enabled,
                options: input.options,
            },
        )
        .await?,
    ))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<AiDeletedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        AiProvidersDelete::run(&ctx, AiProvidersDeleteInput { id }).await?,
    ))
}

pub async fn add_key(
    State(state): State<AppState>,
    Path(provider_id): Path<i64>,
    Json(input): Json<KeyInput>,
) -> Result<(StatusCode, Json<AiCreatedIdOutput>), CapError> {
    let ctx = CapContext::from(&state);
    Ok((
        StatusCode::CREATED,
        Json(
            AiKeysAdd::run(
                &ctx,
                AiKeysAddInput {
                    provider_id,
                    key_label: input.key_label,
                    api_key: input.api_key,
                    is_active: input.is_active,
                },
            )
            .await?,
        ),
    ))
}

pub async fn update_key(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(input): Json<KeyPatch>,
) -> Result<Json<AiUpdatedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        AiKeysUpdate::run(
            &ctx,
            AiKeysUpdateInput {
                id,
                key_label: input.key_label,
                api_key: input.api_key,
                is_active: input.is_active,
            },
        )
        .await?,
    ))
}

pub async fn delete_key(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<AiDeletedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        AiKeysDelete::run(&ctx, AiKeysDeleteInput { id }).await?,
    ))
}

pub async fn test_connection(
    State(state): State<AppState>,
    Json(input): Json<TestConnectionInput>,
) -> Result<Json<crate::capabilities::ai::AiTestOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(AiTest::run(&ctx, input).await?))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/ai/providers", get(list).post(create))
        .route(
            "/api/ai/providers/{id}",
            axum::routing::patch(update).delete(delete),
        )
        .route("/api/ai/providers/{id}/keys", axum::routing::post(add_key))
        .route(
            "/api/ai/keys/{id}",
            axum::routing::patch(update_key).delete(delete_key),
        )
        .route("/api/ai/test", axum::routing::post(test_connection))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_provider_with_null_options_uses_defaults() {
        let pool = crate::db::test_pool().await.unwrap();
        sqlx::query(
            "INSERT INTO ai_providers (role, provider_name, base_url, model_name) \
             VALUES ('embedding', 'E', 'http://example.test', 'm')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let credentials = active_credentials(&pool, "embedding").await.unwrap();
        assert_eq!(credentials.len(), 1);
        assert!(credentials[0].options_json.is_none());
        assert_eq!(
            provider_options::embedding_options_from_json(
                credentials[0].options_json.as_deref()
            ),
            provider_options::embedding_defaults()
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn effective_llm_options_reads_options_from_enabled_provider() {
        let pool = crate::db::test_pool().await.unwrap();
        sqlx::query(
            "INSERT INTO ai_providers \
             (role, provider_name, base_url, model_name, is_enabled, options_json) \
             VALUES ('llm', 'L', 'http://example.test', 'm', 1, ?)",
        )
        .bind(r#"{"chat_top_k":3,"context_token_budget":1024}"#)
        .execute(&pool)
        .await
        .unwrap();
        let options = effective_llm_options(&pool).await.unwrap();
        assert_eq!(options.chat_top_k, 3);
        assert_eq!(options.context_token_budget, 1024);
        assert_eq!(options.timeout_secs, 180);
        assert_eq!(options.temperature, None);
        pool.close().await;
    }

    #[test]
    fn options_payload_exposes_defaults_effective_and_overridden() {
        let payload = options_payload("llm", Some(r#"{"temperature":0.2}"#));
        assert_eq!(payload["effective"]["temperature"], 0.2);
        assert!(payload["defaults"]["temperature"].is_null());
        assert_eq!(payload["overridden"], json!(["temperature"]));

        let payload = options_payload("embedding", None);
        assert_eq!(payload["effective"]["batch_size"], 32);
        assert_eq!(payload["defaults"]["timeout_secs"], 120);
        assert_eq!(payload["overridden"], json!([]));
    }

    #[tokio::test]
    async fn embedding_dimension_keys_are_per_provider() {
        let pool = crate::db::test_pool().await.unwrap();
        record_embedding_dimension(&pool, 1, 1024).await.unwrap();
        record_embedding_dimension(&pool, 2, 1536).await.unwrap();
        for (provider_id, expected) in [(1, "1024"), (2, "1536")] {
            let stored: Option<String> = sqlx::query_scalar(
                "SELECT value FROM app_settings WHERE key = ?",
            )
            .bind(format!("embedding_dimension:{provider_id}"))
            .fetch_optional(&pool)
            .await
            .unwrap();
            assert_eq!(stored.as_deref(), Some(expected));
        }
        pool.close().await;
    }

    #[tokio::test]
    async fn claim_credentials_rotates_round_robin_across_keyed_and_keyless_providers() {
        let pool = crate::db::test_pool().await.unwrap();
        // Provider 1: keyless (e.g. Ollama Lokal)
        let p1 = sqlx::query(
            "INSERT INTO ai_providers (role, provider_name, base_url, model_name, is_enabled) \
             VALUES ('llm', 'Ollama', 'http://localhost:11434/v1', 'qwen2.5:7b', 1)",
        )
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        // Provider 2: with 2 active keys and 1 disabled key
        let p2 = sqlx::query(
            "INSERT INTO ai_providers (role, provider_name, base_url, model_name, is_enabled) \
             VALUES ('llm', 'OpenAI', 'https://api.openai.com/v1', 'gpt-4o-mini', 1)",
        )
        .execute(&pool)
        .await
        .unwrap()
        .last_insert_rowid();
        sqlx::query("INSERT INTO ai_api_keys (provider_id, key_label, api_key, is_active) VALUES (?, 'Key A', 'sk-a', 1)")
            .bind(p2).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO ai_api_keys (provider_id, key_label, api_key, is_active) VALUES (?, 'Key B', 'sk-b', 1)")
            .bind(p2).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO ai_api_keys (provider_id, key_label, api_key, is_active) VALUES (?, 'Key Off', 'sk-off', 0)")
            .bind(p2).execute(&pool).await.unwrap();

        let mut seen = Vec::new();
        for _ in 0..3 {
            let creds = claim_credentials(&pool, "llm").await.unwrap();
            assert_eq!(creds.len(), 3);
            seen.push((creds[0].provider_id, creds[0].api_key.clone()));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(
            seen,
            vec![
                (p1, String::new()),
                (p2, "sk-a".to_string()),
                (p2, "sk-b".to_string()),
            ]
        );
        // 4th call wraps back to p1
        let fourth = claim_credentials(&pool, "llm").await.unwrap();
        assert_eq!(fourth[0].provider_id, p1);
        pool.close().await;
    }
}

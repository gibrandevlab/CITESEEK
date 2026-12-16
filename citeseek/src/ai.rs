// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Json, Router, routing::get};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

use crate::AppState;
use crate::errors::AppError;

#[derive(Debug, Clone)]
pub struct ProviderCredential {
    pub key_id: Option<i64>,
    pub provider_name: String,
    pub base_url: String,
    pub model_name: String,
    pub api_key: String,
}

#[derive(Debug, Deserialize)]
pub struct RoleQuery {
    role: String,
}

#[derive(Debug, Deserialize)]
pub struct ProviderInput {
    pub role: String,
    pub provider_name: String,
    pub base_url: String,
    pub model_name: String,
    #[serde(default = "default_enabled")]
    pub is_enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct ProviderPatch {
    pub provider_name: Option<String>,
    pub base_url: Option<String>,
    pub model_name: Option<String>,
    pub is_enabled: Option<bool>,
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

#[derive(Debug, Deserialize)]
pub struct TestConnectionInput {
    pub provider_id: i64,
    pub key_id: Option<i64>,
}

#[derive(Debug, Serialize)]
struct ProviderResponse {
    id: i64,
    role: String,
    provider_name: String,
    base_url: String,
    model_name: String,
    is_enabled: bool,
    keys: Vec<KeyResponse>,
}

#[derive(Debug, Serialize)]
struct KeyResponse {
    id: i64,
    key_label: String,
    has_api_key: bool,
    is_active: bool,
    last_used_at: Option<String>,
}

fn default_enabled() -> bool {
    true
}

fn validate_role(role: &str) -> Result<(), AppError> {
    if matches!(role, "llm" | "embedding") {
        Ok(())
    } else {
        Err(AppError::BadRequest(
            "role harus bernilai 'llm' atau 'embedding'".to_string(),
        ))
    }
}

fn validate_provider(input: &ProviderInput) -> Result<(), AppError> {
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
    Ok(())
}

pub async fn active_credentials(
    pool: &SqlitePool,
    role: &str,
) -> Result<Vec<ProviderCredential>, AppError> {
    validate_role(role)?;
    let rows = sqlx::query(
        "SELECT p.id AS provider_id, k.id AS key_id, p.provider_name, p.base_url, \
         p.model_name, COALESCE(k.api_key, '') AS api_key \
         FROM ai_providers p \
         LEFT JOIN ai_api_keys k ON k.provider_id = p.id AND k.is_active = 1 \
         WHERE p.role = ? AND p.is_enabled = 1 \
           AND (k.id IS NOT NULL OR NOT EXISTS \
             (SELECT 1 FROM ai_api_keys existing WHERE existing.provider_id = p.id)) \
         ORDER BY (k.last_used_at IS NOT NULL), k.last_used_at, k.id, p.id",
    )
    .bind(role)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(ProviderCredential {
                key_id: row.try_get("key_id")?,
                provider_name: row.try_get("provider_name")?,
                base_url: row.try_get("base_url")?,
                model_name: row.try_get("model_name")?,
                api_key: row.try_get("api_key")?,
            })
        })
        .collect()
}

pub async fn claim_credentials(
    pool: &SqlitePool,
    role: &str,
) -> Result<Vec<ProviderCredential>, AppError> {
    let credentials = active_credentials(pool, role).await?;
    if let Some(first) = credentials.iter().find(|candidate| candidate.key_id.is_some()) {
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
    }
    Ok(())
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<RoleQuery>,
) -> Result<Json<Value>, AppError> {
    validate_role(&query.role)?;
    let providers = sqlx::query(
        "SELECT id, role, provider_name, base_url, model_name, is_enabled \
         FROM ai_providers WHERE role = ? ORDER BY id",
    )
    .bind(&query.role)
    .fetch_all(&state.db)
    .await?;
    let mut result = Vec::with_capacity(providers.len());
    for row in providers {
        let provider_id: i64 = row.try_get("id")?;
        let keys = sqlx::query(
            "SELECT id, key_label, length(api_key) > 0 AS has_api_key, \
             is_active, last_used_at FROM ai_api_keys WHERE provider_id = ? ORDER BY id",
        )
        .bind(provider_id)
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .map(|key| {
            Ok(KeyResponse {
                id: key.try_get("id")?,
                key_label: key.try_get("key_label")?,
                has_api_key: key.try_get("has_api_key")?,
                is_active: key.try_get("is_active")?,
                last_used_at: key.try_get("last_used_at")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        result.push(ProviderResponse {
            id: provider_id,
            role: row.try_get("role")?,
            provider_name: row.try_get("provider_name")?,
            base_url: row.try_get("base_url")?,
            model_name: row.try_get("model_name")?,
            is_enabled: row.try_get("is_enabled")?,
            keys,
        });
    }
    Ok(Json(json!({ "providers": result })))
}

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<ProviderInput>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    validate_provider(&input)?;
    let result = sqlx::query(
        "INSERT INTO ai_providers (role, provider_name, base_url, model_name, is_enabled) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(input.role.trim())
    .bind(input.provider_name.trim())
    .bind(input.base_url.trim().trim_end_matches('/'))
    .bind(input.model_name.trim())
    .bind(input.is_enabled)
    .execute(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": result.last_insert_rowid() })),
    ))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(input): Json<ProviderPatch>,
) -> Result<Json<Value>, AppError> {
    let row = sqlx::query(
        "SELECT role, provider_name, base_url, model_name, is_enabled \
         FROM ai_providers WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("provider {id} tidak ditemukan")))?;
    let candidate = ProviderInput {
        role: row.try_get("role")?,
        provider_name: input
            .provider_name
            .unwrap_or(row.try_get("provider_name")?),
        base_url: input.base_url.unwrap_or(row.try_get("base_url")?),
        model_name: input.model_name.unwrap_or(row.try_get("model_name")?),
        is_enabled: input.is_enabled.unwrap_or(row.try_get("is_enabled")?),
    };
    validate_provider(&candidate)?;
    sqlx::query(
        "UPDATE ai_providers SET provider_name = ?, base_url = ?, model_name = ?, \
         is_enabled = ? WHERE id = ?",
    )
    .bind(candidate.provider_name.trim())
    .bind(candidate.base_url.trim().trim_end_matches('/'))
    .bind(candidate.model_name.trim())
    .bind(candidate.is_enabled)
    .bind(id)
    .execute(&state.db)
    .await?;
    Ok(Json(json!({ "updated": true })))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, AppError> {
    let result = sqlx::query("DELETE FROM ai_providers WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("provider {id} tidak ditemukan")));
    }
    Ok(Json(json!({ "deleted": true })))
}

pub async fn add_key(
    State(state): State<AppState>,
    Path(provider_id): Path<i64>,
    Json(input): Json<KeyInput>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    if input.key_label.trim().is_empty() {
        return Err(AppError::BadRequest(
            "label API key tidak boleh kosong".to_string(),
        ));
    }
    let result = sqlx::query(
        "INSERT INTO ai_api_keys (provider_id, key_label, api_key, is_active) \
         SELECT id, ?, ?, ? FROM ai_providers WHERE id = ?",
    )
    .bind(input.key_label.trim())
    .bind(input.api_key.trim())
    .bind(input.is_active)
    .bind(provider_id)
    .execute(&state.db)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "provider {provider_id} tidak ditemukan"
        )));
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": result.last_insert_rowid() })),
    ))
}

pub async fn update_key(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(input): Json<KeyPatch>,
) -> Result<Json<Value>, AppError> {
    let row = sqlx::query("SELECT key_label, api_key, is_active FROM ai_api_keys WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("API key {id} tidak ditemukan")))?;
    let key_label = input.key_label.unwrap_or(row.try_get("key_label")?);
    if key_label.trim().is_empty() {
        return Err(AppError::BadRequest(
            "label API key tidak boleh kosong".to_string(),
        ));
    }
    let api_key = input.api_key.unwrap_or(row.try_get("api_key")?);
    let is_active = input.is_active.unwrap_or(row.try_get("is_active")?);
    sqlx::query("UPDATE ai_api_keys SET key_label = ?, api_key = ?, is_active = ? WHERE id = ?")
        .bind(key_label.trim())
        .bind(api_key.trim())
        .bind(is_active)
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(Json(json!({ "updated": true })))
}

pub async fn delete_key(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, AppError> {
    let result = sqlx::query("DELETE FROM ai_api_keys WHERE id = ?")
        .bind(id)
        .execute(&state.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("API key {id} tidak ditemukan")));
    }
    Ok(Json(json!({ "deleted": true })))
}

pub async fn test_connection(
    State(state): State<AppState>,
    Json(input): Json<TestConnectionInput>,
) -> Result<Json<Value>, AppError> {
    let provider = sqlx::query(
        "SELECT p.role, p.provider_name, p.base_url, p.model_name, \
         COALESCE(k.api_key, '') AS api_key FROM ai_providers p \
         LEFT JOIN ai_api_keys k ON k.id = ? AND k.provider_id = p.id \
         WHERE p.id = ?",
    )
    .bind(input.key_id)
    .bind(input.provider_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("provider tidak ditemukan".to_string()))?;
    let role: String = provider.try_get("role")?;
    let base_url: String = provider.try_get("base_url")?;
    let model_name: String = provider.try_get("model_name")?;
    let api_key: String = provider.try_get("api_key")?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|error| AppError::Internal(format!("HTTP client gagal dibuat: {error}")))?;
    let (path, body) = if role == "llm" {
        (
            "chat/completions",
            json!({
                "model": model_name,
                "messages": [{"role":"user","content":"Reply with OK."}],
                "max_tokens": 8
            }),
        )
    } else {
        (
            "embeddings",
            json!({ "model": model_name, "input": ["CiteSeek connection test"] }),
        )
    };
    let mut request = client
        .post(format!("{}/{path}", base_url.trim_end_matches('/')))
        .json(&body);
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    let response = request
        .send()
        .await
        .map_err(|error| AppError::External(format!("koneksi provider gagal: {error}")))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::External(format!(
            "provider merespons HTTP {status}: {}",
            body.chars().take(240).collect::<String>()
        )));
    }
    Ok(Json(json!({
        "ok": true,
        "message": format!("Koneksi {} berhasil.", provider.try_get::<String, _>("provider_name")?)
    })))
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

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;

use crate::ai::{
    KeyResponse, ProviderInput, ProviderResponse, TestConnectionInput, detected_dimension,
    options_payload, validate_provider, validate_role,
};
use crate::errors::AppError;
use crate::provider_options::{self, RawOptions};

use super::{CapContext, CapError, Capability};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct AiProvidersListInput {
    pub role: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AiProvidersListOutput {
    pub providers: Vec<ProviderResponse>,
}

pub struct AiProvidersList;

#[async_trait]
impl Capability for AiProvidersList {
    type Input = AiProvidersListInput;
    type Output = AiProvidersListOutput;

    const NAME: &'static str = "ai.providers.list";
    const DESCRIPTION: &'static str =
        "List configured AI providers and their keys for a role (llm or embedding).";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        validate_role(&input.role)?;
        let providers = sqlx::query(
            "SELECT id, role, provider_name, base_url, model_name, is_enabled, options_json \
             FROM ai_providers WHERE role = ? ORDER BY id",
        )
        .bind(&input.role)
        .fetch_all(ctx.db())
        .await?;
        let mut result = Vec::with_capacity(providers.len());
        for row in providers {
            let provider_id: i64 = row.try_get("id")?;
            let keys = sqlx::query(
                "SELECT id, key_label, length(api_key) > 0 AS has_api_key, \
                 is_active, last_used_at FROM ai_api_keys WHERE provider_id = ? ORDER BY id",
            )
            .bind(provider_id)
            .fetch_all(ctx.db())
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
            let role: String = row.try_get("role")?;
            let options_json: Option<String> = row.try_get("options_json")?;
            let dimension = if role == "embedding" {
                detected_dimension(ctx.db(), provider_id).await
            } else {
                None
            };
            result.push(ProviderResponse {
                id: provider_id,
                options: options_payload(&role, options_json.as_deref()),
                role,
                provider_name: row.try_get("provider_name")?,
                base_url: row.try_get("base_url")?,
                model_name: row.try_get("model_name")?,
                is_enabled: row.try_get("is_enabled")?,
                keys,
                dimension,
            });
        }
        Ok(AiProvidersListOutput { providers: result })
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AiCreatedIdOutput {
    pub id: i64,
}

pub struct AiProvidersCreate;

#[async_trait]
impl Capability for AiProvidersCreate {
    type Input = ProviderInput;
    type Output = AiCreatedIdOutput;

    const NAME: &'static str = "ai.providers.create";
    const DESCRIPTION: &'static str = "Create an AI provider and optionally its first API key.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        validate_provider(&input)?;
        let options_json = input
            .options
            .as_ref()
            .map(|raw| provider_options::normalized(raw.clone()))
            .and_then(|raw| provider_options::to_stored_json(&raw));
        let result = sqlx::query(
            "INSERT INTO ai_providers (role, provider_name, base_url, model_name, is_enabled, options_json) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(input.role.trim())
        .bind(input.provider_name.trim())
        .bind(input.base_url.trim().trim_end_matches('/'))
        .bind(input.model_name.trim())
        .bind(input.is_enabled)
        .bind(options_json)
        .execute(ctx.db())
        .await?;
        let provider_id = result.last_insert_rowid();
        if input.role.trim() == "embedding" && input.is_enabled {
            sqlx::query("UPDATE ai_providers SET is_enabled = 0 WHERE role = 'embedding' AND id != ?")
                .bind(provider_id)
                .execute(ctx.db())
                .await?;
        }
        if let Some(api_key) = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            let label = input
                .key_label
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .unwrap_or("Key 1");
            sqlx::query(
                "INSERT INTO ai_api_keys (provider_id, key_label, api_key, is_active) VALUES (?, ?, ?, 1)",
            )
            .bind(provider_id)
            .bind(label)
            .bind(api_key)
            .execute(ctx.db())
            .await?;
        }
        Ok(AiCreatedIdOutput { id: provider_id })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct AiProvidersUpdateInput {
    pub id: i64,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub is_enabled: Option<bool>,
    #[serde(default)]
    pub options: Option<RawOptions>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AiUpdatedOutput {
    pub updated: bool,
}

pub struct AiProvidersUpdate;

#[async_trait]
impl Capability for AiProvidersUpdate {
    type Input = AiProvidersUpdateInput;
    type Output = AiUpdatedOutput;

    const NAME: &'static str = "ai.providers.update";
    const DESCRIPTION: &'static str = "Update an AI provider's metadata, enablement, or options.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let row = sqlx::query(
            "SELECT role, provider_name, base_url, model_name, is_enabled, options_json \
             FROM ai_providers WHERE id = ?",
        )
        .bind(input.id)
        .fetch_optional(ctx.db())
        .await?
        .ok_or_else(|| CapError::not_found(format!("provider {} tidak ditemukan", input.id)))?;
        let new_options = input.options;
        let candidate = ProviderInput {
            role: row.try_get("role")?,
            provider_name: input.provider_name.unwrap_or(row.try_get("provider_name")?),
            base_url: input.base_url.unwrap_or(row.try_get("base_url")?),
            model_name: input.model_name.unwrap_or(row.try_get("model_name")?),
            is_enabled: input.is_enabled.unwrap_or(row.try_get("is_enabled")?),
            options: new_options.clone(),
            api_key: None,
            key_label: None,
        };
        validate_provider(&candidate)?;
        let options_json = match &new_options {
            Some(raw) => {
                let raw = provider_options::normalized(raw.clone());
                provider_options::to_stored_json(&raw)
            }
            None => row.try_get::<Option<String>, _>("options_json")?,
        };
        sqlx::query(
            "UPDATE ai_providers SET provider_name = ?, base_url = ?, model_name = ?, \
             is_enabled = ?, options_json = ? WHERE id = ?",
        )
        .bind(candidate.provider_name.trim())
        .bind(candidate.base_url.trim().trim_end_matches('/'))
        .bind(candidate.model_name.trim())
        .bind(candidate.is_enabled)
        .bind(options_json)
        .bind(input.id)
        .execute(ctx.db())
        .await?;
        if candidate.role == "embedding" && candidate.is_enabled {
            sqlx::query("UPDATE ai_providers SET is_enabled = 0 WHERE role = 'embedding' AND id != ?")
                .bind(input.id)
                .execute(ctx.db())
                .await?;
        }
        Ok(AiUpdatedOutput { updated: true })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct AiProvidersDeleteInput {
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AiDeletedOutput {
    pub deleted: bool,
}

pub struct AiProvidersDelete;

#[async_trait]
impl Capability for AiProvidersDelete {
    type Input = AiProvidersDeleteInput;
    type Output = AiDeletedOutput;

    const NAME: &'static str = "ai.providers.delete";
    const DESCRIPTION: &'static str = "Permanently delete an AI provider.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = true;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let result = sqlx::query("DELETE FROM ai_providers WHERE id = ?")
            .bind(input.id)
            .execute(ctx.db())
            .await?;
        if result.rows_affected() == 0 {
            return Err(CapError::not_found(format!(
                "provider {} tidak ditemukan",
                input.id
            )));
        }
        Ok(AiDeletedOutput { deleted: true })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct AiKeysAddInput {
    pub provider_id: i64,
    pub key_label: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_true")]
    pub is_active: bool,
}

pub struct AiKeysAdd;

#[async_trait]
impl Capability for AiKeysAdd {
    type Input = AiKeysAddInput;
    type Output = AiCreatedIdOutput;

    const NAME: &'static str = "ai.keys.add";
    const DESCRIPTION: &'static str = "Add an API key to an existing AI provider.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        if input.key_label.trim().is_empty() {
            return Err(CapError::bad_request("label API key tidak boleh kosong"));
        }
        let result = sqlx::query(
            "INSERT INTO ai_api_keys (provider_id, key_label, api_key, is_active) \
             SELECT id, ?, ?, ? FROM ai_providers WHERE id = ?",
        )
        .bind(input.key_label.trim())
        .bind(input.api_key.trim())
        .bind(input.is_active)
        .bind(input.provider_id)
        .execute(ctx.db())
        .await?;
        if result.rows_affected() == 0 {
            return Err(CapError::not_found(format!(
                "provider {} tidak ditemukan",
                input.provider_id
            )));
        }
        Ok(AiCreatedIdOutput {
            id: result.last_insert_rowid(),
        })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct AiKeysUpdateInput {
    pub id: i64,
    #[serde(default)]
    pub key_label: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub is_active: Option<bool>,
}

pub struct AiKeysUpdate;

#[async_trait]
impl Capability for AiKeysUpdate {
    type Input = AiKeysUpdateInput;
    type Output = AiUpdatedOutput;

    const NAME: &'static str = "ai.keys.update";
    const DESCRIPTION: &'static str = "Update an API key's label, secret, or active flag.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let row = sqlx::query("SELECT key_label, api_key, is_active FROM ai_api_keys WHERE id = ?")
            .bind(input.id)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| {
                CapError::not_found(format!("API key {} tidak ditemukan", input.id))
            })?;
        let key_label = input.key_label.unwrap_or(row.try_get("key_label")?);
        if key_label.trim().is_empty() {
            return Err(CapError::bad_request("label API key tidak boleh kosong"));
        }
        let api_key = input.api_key.unwrap_or(row.try_get("api_key")?);
        let is_active = input.is_active.unwrap_or(row.try_get("is_active")?);
        sqlx::query("UPDATE ai_api_keys SET key_label = ?, api_key = ?, is_active = ? WHERE id = ?")
            .bind(key_label.trim())
            .bind(api_key.trim())
            .bind(is_active)
            .bind(input.id)
            .execute(ctx.db())
            .await?;
        Ok(AiUpdatedOutput { updated: true })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct AiKeysDeleteInput {
    pub id: i64,
}

pub struct AiKeysDelete;

#[async_trait]
impl Capability for AiKeysDelete {
    type Input = AiKeysDeleteInput;
    type Output = AiDeletedOutput;

    const NAME: &'static str = "ai.keys.delete";
    const DESCRIPTION: &'static str = "Permanently delete an API key.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = true;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let result = sqlx::query("DELETE FROM ai_api_keys WHERE id = ?")
            .bind(input.id)
            .execute(ctx.db())
            .await?;
        if result.rows_affected() == 0 {
            return Err(CapError::not_found(format!(
                "API key {} tidak ditemukan",
                input.id
            )));
        }
        Ok(AiDeletedOutput { deleted: true })
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AiTestOutput {
    pub ok: bool,
    pub message: String,
}

pub struct AiTest;

#[async_trait]
impl Capability for AiTest {
    type Input = TestConnectionInput;
    type Output = AiTestOutput;

    const NAME: &'static str = "ai.test";
    const DESCRIPTION: &'static str = "Send a small probe request to verify an AI provider connection.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let provider = sqlx::query(
            "SELECT p.role, p.provider_name, p.base_url, p.model_name, \
             COALESCE(k.api_key, '') AS api_key FROM ai_providers p \
             LEFT JOIN ai_api_keys k ON k.id = ? AND k.provider_id = p.id \
             WHERE p.id = ?",
        )
        .bind(input.key_id)
        .bind(input.provider_id)
        .fetch_optional(ctx.db())
        .await?
        .ok_or_else(|| CapError::not_found("provider tidak ditemukan"))?;
        let role: String = provider.try_get("role")?;
        let base_url: String = provider.try_get("base_url")?;
        let model_name: String = provider.try_get("model_name")?;
        let api_key: String = provider.try_get("api_key")?;
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|error| CapError::internal(format!("HTTP client gagal dibuat: {error}")))?;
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
        let response = request.send().await.map_err(|error| {
            CapError::App(AppError::External(format!("koneksi provider gagal: {error}")))
        })?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(CapError::App(AppError::External(format!(
                "provider merespons HTTP {status}: {}",
                body.chars().take(240).collect::<String>()
            ))));
        }
        Ok(AiTestOutput {
            ok: true,
            message: format!(
                "Koneksi {} berhasil.",
                provider.try_get::<String, _>("provider_name")?
            ),
        })
    }
}

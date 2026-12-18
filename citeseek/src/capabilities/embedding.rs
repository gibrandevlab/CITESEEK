// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::embedding_provider::ProviderKind;
use crate::index_meta;
use crate::model_download::{
    DownloadProgress, ModelStatus, OllamaStatus, platform_supported, selected_provider,
    set_provider,
};

use super::{CapContext, CapError, Capability, EmptyInput};

async fn sync_index_switch(ctx: &CapContext, kind: ProviderKind) -> Result<(), CapError> {
    let model = ctx
        .embed()
        .resolve_model()
        .await
        .unwrap_or_else(|_| ctx.embed().model().to_string());
    let target = crate::embeddings::index_identity(kind, &model);
    index_meta::check_provider_switch(ctx.db(), &target).await?;
    Ok(())
}

pub struct EmbeddingStatus;

#[async_trait]
impl Capability for EmbeddingStatus {
    type Input = EmptyInput;
    type Output = ModelStatus;

    const NAME: &'static str = "embedding.status";
    const DESCRIPTION: &'static str =
        "Get current embedding model, active provider, download progress, index, and Ollama status.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let status = ctx
            .models()
            .status(ctx.db(), ctx.config().embed_provider, &ctx.config().ollama_url)
            .await?;
        Ok(status)
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EmbeddingProviderGetOutput {
    pub provider: ProviderKind,
    pub available: [ProviderKind; 3],
    pub platform_supported: bool,
}

pub struct EmbeddingProviderGet;

#[async_trait]
impl Capability for EmbeddingProviderGet {
    type Input = EmptyInput;
    type Output = EmbeddingProviderGetOutput;

    const NAME: &'static str = "embedding.provider.get";
    const DESCRIPTION: &'static str =
        "Get the currently selected embedding provider and available providers.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let provider = selected_provider(ctx.db(), ctx.config().embed_provider).await;
        Ok(EmbeddingProviderGetOutput {
            provider,
            available: ProviderKind::ALL,
            platform_supported: platform_supported(),
        })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct EmbeddingProviderSetInput {
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EmbeddingProviderSetOutput {
    pub provider: ProviderKind,
}

pub struct EmbeddingProviderSet;

#[async_trait]
impl Capability for EmbeddingProviderSet {
    type Input = EmbeddingProviderSetInput;
    type Output = EmbeddingProviderSetOutput;

    const NAME: &'static str = "embedding.provider.set";
    const DESCRIPTION: &'static str =
        "Set the active embedding provider ('native', 'ollama', or 'api').";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let kind = ProviderKind::parse(&input.provider).ok_or_else(|| {
            CapError::bad_request("provider harus 'native', 'ollama', atau 'api'")
        })?;
        if kind == ProviderKind::Native && !ctx.models().is_ready().await {
            return Err(CapError::bad_request(
                "model native belum diunduh; unduh model lalu aktifkan terlebih dahulu",
            ));
        }
        set_provider(ctx.db(), kind).await?;
        sync_index_switch(ctx, kind).await?;
        Ok(EmbeddingProviderSetOutput { provider: kind })
    }
}

pub struct EmbeddingModelDownload;

#[async_trait]
impl Capability for EmbeddingModelDownload {
    type Input = EmptyInput;
    type Output = DownloadProgress;

    const NAME: &'static str = "embedding.model.download";
    const DESCRIPTION: &'static str =
        "Start downloading the native ONNX embedding model in the background.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        ctx.models().start_download()?;
        Ok(ctx.models().progress())
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EmbeddingModelCancelOutput {
    pub cancelled: bool,
}

pub struct EmbeddingModelCancel;

#[async_trait]
impl Capability for EmbeddingModelCancel {
    type Input = EmptyInput;
    type Output = EmbeddingModelCancelOutput;

    const NAME: &'static str = "embedding.model.cancel";
    const DESCRIPTION: &'static str =
        "Cancel an in-progress native embedding model download.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let cancelled = ctx.models().cancel_download();
        Ok(EmbeddingModelCancelOutput { cancelled })
    }
}

pub struct EmbeddingModelActivate;

#[async_trait]
impl Capability for EmbeddingModelActivate {
    type Input = EmptyInput;
    type Output = ModelStatus;

    const NAME: &'static str = "embedding.model.activate";
    const DESCRIPTION: &'static str =
        "Activate the downloaded native embedding model and synchronize index metadata.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        ctx.models().activate(ctx.db()).await?;
        sync_index_switch(ctx, ProviderKind::Native).await?;
        let status = ctx
            .models()
            .status(ctx.db(), ctx.config().embed_provider, &ctx.config().ollama_url)
            .await?;
        Ok(status)
    }
}

pub struct EmbeddingModelDelete;

#[async_trait]
impl Capability for EmbeddingModelDelete {
    type Input = EmptyInput;
    type Output = ModelStatus;

    const NAME: &'static str = "embedding.model.delete";
    const DESCRIPTION: &'static str =
        "Delete the downloaded native embedding model files from disk.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = true;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let was_native =
            selected_provider(ctx.db(), ctx.config().embed_provider).await == ProviderKind::Native;
        ctx.models().delete(ctx.db()).await?;
        if was_native {
            let fallback = selected_provider(ctx.db(), ctx.config().embed_provider).await;
            sync_index_switch(ctx, fallback).await?;
        }
        let status = ctx
            .models()
            .status(ctx.db(), ctx.config().embed_provider, &ctx.config().ollama_url)
            .await?;
        Ok(status)
    }
}

pub struct EmbeddingOllamaDetect;

#[async_trait]
impl Capability for EmbeddingOllamaDetect {
    type Input = EmptyInput;
    type Output = OllamaStatus;

    const NAME: &'static str = "embedding.ollama.detect";
    const DESCRIPTION: &'static str =
        "Detect a running local Ollama instance and available embedding models.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        Ok(ctx.models().detect_ollama(&ctx.config().ollama_url).await)
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EmbeddingIndexRebuildOutput {
    pub rebuilt_chunks: usize,
    pub status: ModelStatus,
}

pub struct EmbeddingIndexRebuild;

#[async_trait]
impl Capability for EmbeddingIndexRebuild {
    type Input = EmptyInput;
    type Output = EmbeddingIndexRebuildOutput;

    const NAME: &'static str = "embedding.index.rebuild";
    const DESCRIPTION: &'static str =
        "Rebuild all stored chunk embeddings using the currently active embedding provider.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT c.id, COALESCE(NULLIF(p.file_hash, ''), 'paper:' || p.id) AS file_hash, c.text \
             FROM chunks c JOIN papers p ON p.id = c.paper_id ORDER BY c.id",
        )
        .fetch_all(ctx.db())
        .await?;

        sqlx::query("DELETE FROM embeddings")
            .execute(ctx.db())
            .await?;
        index_meta::reset(ctx.db()).await?;

        let mut rebuilt_chunks: usize = 0;
        for batch in rows.chunks(32) {
            let texts: Vec<String> = batch.iter().map(|(_, _, text)| text.clone()).collect();
            let output = ctx.embed().embed_passages_with_model(&texts).await?;
            if output.vectors.len() != batch.len() {
                return Err(CapError::invalid_response(format!(
                    "jumlah vektor {} tidak cocok dengan jumlah chunk {}",
                    output.vectors.len(),
                    batch.len()
                )));
            }
            let mut tx = ctx.db().begin().await?;
            for ((chunk_id, file_hash, _), vector) in batch.iter().zip(output.vectors.iter()) {
                let encoded = crate::vector::encode_vector(vector);
                sqlx::query(
                    "INSERT INTO embeddings (file_hash, model, chunk_id, vector) VALUES (?, ?, ?, ?)",
                )
                .bind(file_hash)
                .bind(&output.model)
                .bind(chunk_id)
                .bind(encoded)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
            rebuilt_chunks += batch.len();
        }

        let status = ctx
            .models()
            .status(ctx.db(), ctx.config().embed_provider, &ctx.config().ollama_url)
            .await?;
        Ok(EmbeddingIndexRebuildOutput {
            rebuilt_chunks,
            status,
        })
    }
}

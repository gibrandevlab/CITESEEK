// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::models::Paper;
use crate::store;
use crate::workspace;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PdfOutput {
    pub bytes: Vec<u8>,
}

fn is_safe_file_hash(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

async fn pdf_bytes_for_paper(ctx: &CapContext, paper: &Paper) -> Result<Vec<u8>, CapError> {
    if paper.abstract_only {
        return Err(CapError::not_found(
            "paper ini hanya memiliki abstrak; PDF tidak tersedia",
        ));
    }
    let path = if let Some(relative) = paper
        .pdf_rel_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let root = workspace::current_root(
            ctx.db(),
            std::path::Path::new(&ctx.config().workspace_root),
        )
        .await?;
        workspace::resolve_relative(&root, relative)?
    } else {
        let hash = paper
            .file_hash
            .as_deref()
            .filter(|hash| is_safe_file_hash(hash))
            .ok_or_else(|| CapError::not_found("PDF paper ini tidak tersimpan"))?;
        std::path::Path::new(&ctx.config().data_dir)
            .join("pdfs")
            .join(format!("{hash}.pdf"))
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => Ok(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(CapError::not_found("PDF paper ini tidak tersimpan"))
        }
        Err(err) => Err(CapError::App(AppError::Io(err))),
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct PapersPdfGetInput {
    pub id: String,
}

pub struct PapersPdfGet;

#[async_trait]
impl Capability for PapersPdfGet {
    type Input = PapersPdfGetInput;
    type Output = PdfOutput;

    const NAME: &'static str = "papers.pdf.get";
    const DESCRIPTION: &'static str = "Fetch the stored PDF bytes for a paper by id.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let paper = store::get_paper(ctx.db(), &input.id)
            .await?
            .ok_or_else(|| CapError::not_found(format!("paper {} tidak ditemukan", input.id)))?;
        let bytes = pdf_bytes_for_paper(ctx, &paper).await?;
        Ok(PdfOutput { bytes })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsPapersPdfGetInput {
    pub collection_id: String,
    pub doc_id: String,
}

pub struct CollectionsPapersPdfGet;

#[async_trait]
impl Capability for CollectionsPapersPdfGet {
    type Input = CollectionsPapersPdfGetInput;
    type Output = PdfOutput;

    const NAME: &'static str = "collections.papers.pdf.get";
    const DESCRIPTION: &'static str =
        "Fetch the stored PDF bytes for a collection document by collection and document id.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        if !store::collection_contains_paper(ctx.db(), &input.collection_id, &input.doc_id).await? {
            return Err(CapError::not_found(format!(
                "dokumen {} tidak ditemukan di koleksi {}",
                input.doc_id, input.collection_id
            )));
        }
        let paper = store::get_paper(ctx.db(), &input.doc_id)
            .await?
            .ok_or_else(|| CapError::not_found(format!("paper {} tidak ditemukan", input.doc_id)))?;
        let bytes = pdf_bytes_for_paper(ctx, &paper).await?;
        Ok(PdfOutput { bytes })
    }
}

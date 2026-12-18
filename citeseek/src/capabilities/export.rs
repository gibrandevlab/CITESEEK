// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::collections;
use crate::export::{self, ExportFormat};
use crate::store;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ExportCitationsInput {
    pub format: String,
    #[serde(default)]
    pub paper_id: Option<String>,
    #[serde(default)]
    pub collection_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExportCitationsOutput {
    pub filename: String,
    pub content: String,
}

pub struct ExportCitations;

#[async_trait]
impl Capability for ExportCitations {
    type Input = ExportCitationsInput;
    type Output = ExportCitationsOutput;

    const NAME: &'static str = "export.citations";
    const DESCRIPTION: &'static str =
        "Render a paper or collection as APA, IEEE, or BibTeX citations.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let format = ExportFormat::parse(&input.format)?;
        let paper_id = input
            .paper_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let collection_id = input
            .collection_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let papers = match (paper_id, collection_id) {
            (Some(id), None) => {
                let paper = store::get_paper(ctx.db(), id)
                    .await?
                    .ok_or_else(|| CapError::not_found(format!("paper {id} tidak ditemukan")))?;
                vec![paper]
            }
            (None, Some(id)) => {
                let papers = collections::list_collection_papers(ctx.db(), id).await?;
                if papers.is_empty() {
                    return Err(CapError::bad_request(
                        "koleksi ini belum memiliki paper untuk diekspor",
                    ));
                }
                papers
            }
            (Some(_), Some(_)) => {
                return Err(CapError::bad_request(
                    "pilih salah satu: paper_id atau collection_id",
                ));
            }
            (None, None) => {
                return Err(CapError::bad_request(
                    "paper_id atau collection_id wajib diisi",
                ));
            }
        };
        let content = export::export_citations(&papers, format);
        let filename = match format {
            ExportFormat::Apa => "citations-apa.txt",
            ExportFormat::Ieee => "citations-ieee.txt",
            ExportFormat::Bibtex => "citations.bib",
        }
        .to_string();
        Ok(ExportCitationsOutput { filename, content })
    }
}

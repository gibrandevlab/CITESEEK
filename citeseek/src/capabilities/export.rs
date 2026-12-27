// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::collections;
use crate::export::{self, ExportFormat};
use crate::models::Paper;
use crate::sessions;
use crate::store;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ExportCitationsInput {
    pub format: String,
    #[serde(default)]
    pub paper_id: Option<String>,
    #[serde(default)]
    pub collection_id: Option<String>,
    /// Full paper metadata from the client. Search results live in the
    /// browser's memory/session snapshot, so sending the metadata lets export
    /// work even when the id is not (or not yet) stored in SQLite.
    #[serde(default)]
    pub paper: Option<Paper>,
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
        let papers = if let Some(paper) = input.paper {
            if !has_citable_metadata(&paper) {
                return Err(CapError::bad_request(
                    "Metadata artikel tidak lengkap untuk dibuat sitasi: judul, penulis, tahun, jurnal, DOI, dan URL kosong.",
                ));
            }
            vec![paper]
        } else {
            match (paper_id, collection_id) {
                (Some(id), None) => {
                    let paper = match store::get_paper(ctx.db(), id).await? {
                        Some(paper) => Some(paper),
                        None => sessions::find_paper_in_snapshots(ctx.db(), id).await?,
                    }
                    .ok_or_else(|| {
                        tracing::warn!(
                            paper_id = %id,
                            "ekspor sitasi gagal: paper tidak ada di database maupun snapshot sesi"
                        );
                        CapError::not_found(format!(
                            "Artikel dengan ID \"{id}\" tidak ditemukan di penyimpanan lokal CiteSeek dan tidak ada di snapshot sesi pencarian. Jalankan ulang pencarian atau simpan artikel ke koleksi, lalu ekspor kembali."
                        ))
                    })?;
                    // Backfill so later exports and PDF/collection actions resolve directly.
                    if let Err(err) = store::upsert_paper(ctx.db(), &paper).await {
                        tracing::warn!(paper_id = id, error = %err, "gagal menyimpan paper hasil snapshot");
                    }
                    vec![paper]
                }
                (None, Some(id)) => {
                    let papers = collections::list_collection_papers(ctx.db(), id).await?;
                    if papers.is_empty() {
                        return Err(CapError::bad_request(
                            "Koleksi yang dipilih belum berisi artikel. Tambahkan minimal satu artikel ke koleksi sebelum mengekspor sitasi.",
                        ));
                    }
                    papers
                }
                (Some(_), Some(_)) => {
                    return Err(CapError::bad_request(
                        "Pilih salah satu target ekspor: artikel (paper_id) atau koleksi (collection_id), bukan keduanya.",
                    ));
                }
                (None, None) => {
                    return Err(CapError::bad_request(
                        "Tidak ada artikel atau koleksi yang dipilih untuk diekspor. Sertakan paper_id, collection_id, atau metadata paper.",
                    ));
                }
            }
        };
        let content = export::export_citations(&papers, format);
        if content.trim().is_empty() {
            return Err(CapError::bad_request(
                "Sitasi tidak dapat dibuat karena metadata artikel tidak memuat judul, penulis, tahun, jurnal, DOI, atau URL yang bisa dipakai.",
            ));
        }
        let filename = match format {
            ExportFormat::Apa => "citations-apa.txt",
            ExportFormat::Ieee => "citations-ieee.txt",
            ExportFormat::Bibtex => "citations.bib",
        }
        .to_string();
        Ok(ExportCitationsOutput { filename, content })
    }
}

fn has_citable_metadata(paper: &Paper) -> bool {
    !paper.title.trim().is_empty()
        || !paper.authors.is_empty()
        || paper.journal.as_deref().is_some_and(|v| !v.trim().is_empty())
        || paper.year.is_some()
        || paper.doi.as_deref().is_some_and(|v| !v.trim().is_empty())
        || paper.url.as_deref().is_some_and(|v| !v.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::models::Source;
    use crate::search::{SearchRequest, SearchResponse};
    use crate::{AppState, sessions};

    async fn test_state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_string_lossy().to_string();
        let workspace = dir.path().join("workspace").to_string_lossy().to_string();
        let config = Config::from_lookup(|key| match key {
            "DATA_DIR" => Some(data_dir.clone()),
            "CITESEEK_WORKSPACE_ROOT" => Some(workspace.clone()),
            _ => None,
        });
        let pool = crate::db::test_pool().await.unwrap();
        let state = AppState::from_config(config, pool).unwrap();
        (dir, state)
    }

    fn sample_paper(id: &str) -> Paper {
        Paper {
            id: Some(id.to_string()),
            title: "Retrieval-Augmented Generation".to_string(),
            authors: vec!["Ningsih, Rahayu".to_string()],
            journal: Some("Jurnal Reputasi".to_string()),
            year: Some(2024),
            doi: Some("10.31294/reputasi.v1i1.30".to_string()),
            source: Source::JurnalBsi,
            ..Paper::default()
        }
    }

    #[tokio::test]
    async fn exports_metadata_without_a_database_row() {
        let (_dir, state) = test_state().await;
        let ctx = CapContext::from(&state);
        let paper = sample_paper("https://example.org/article/10.1234/abc");
        for format in ["apa", "ieee", "bibtex"] {
            let output = ExportCitations::run(
                &ctx,
                ExportCitationsInput {
                    format: format.to_string(),
                    paper_id: None,
                    collection_id: None,
                    paper: Some(paper.clone()),
                },
            )
            .await
            .unwrap();
            assert!(!output.content.trim().is_empty());
            if format == "bibtex" {
                assert_eq!(output.filename, "citations.bib");
                assert!(output.content.contains("@article{ningsih2024"));
                assert!(output.content.contains("author = {Ningsih, Rahayu}"));
            } else if format == "apa" {
                assert!(output.content.contains("Ningsih, R. (2024)."));
            } else {
                assert!(output.content.contains("R. Ningsih"));
            }
        }
    }

    #[tokio::test]
    async fn exports_paper_id_containing_slashes_from_database() {
        let (_dir, state) = test_state().await;
        let ctx = CapContext::from(&state);
        let id = "oai:ojs.pkp.sfu.ca:article/2555";
        store::upsert_paper(&state.db, &sample_paper(id)).await.unwrap();
        let output = ExportCitations::run(
            &ctx,
            ExportCitationsInput {
                format: "bibtex".to_string(),
                paper_id: Some(id.to_string()),
                collection_id: None,
                paper: None,
            },
        )
        .await
        .unwrap();
        assert!(output.content.contains("10.31294/reputasi.v1i1.30"));
    }

    #[tokio::test]
    async fn falls_back_to_paper_metadata_in_search_snapshot() {
        let (_dir, state) = test_state().await;
        let ctx = CapContext::from(&state);
        let id = "https://doaj.org/article/3b1a52bdd4f248108f99fbf8c66bafb8";
        let paper = sample_paper(id);
        assert!(store::get_paper(&state.db, id).await.unwrap().is_none());

        let session_id = sessions::create_session(
            &state.db,
            "search",
            "rag",
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let request = SearchRequest {
            question: "rag".to_string(),
            filters: Default::default(),
            answer_length: None,
            rerun: false,
        };
        let response = SearchResponse {
            question: "rag".to_string(),
            answer: String::new(),
            papers: vec![paper],
            sources: Vec::new(),
            warnings: Vec::new(),
            reused: false,
            embed_model: None,
        };
        let snapshot = sessions::search_snapshot_json(&request, &response, None).unwrap();
        sessions::complete_session(
            &state.db,
            &session_id,
            "done",
            "",
            "[]",
            &[id.to_string()],
            None,
            None,
            None,
            Some(&snapshot),
        )
        .await
        .unwrap();

        let output = ExportCitations::run(
            &ctx,
            ExportCitationsInput {
                format: "apa".to_string(),
                paper_id: Some(id.to_string()),
                collection_id: None,
                paper: None,
            },
        )
        .await
        .unwrap();
        assert!(output.content.contains("Ningsih, R. (2024)."));
        // Snapshot fallback backfills the paper row for subsequent exports.
        assert!(store::get_paper(&state.db, id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn missing_paper_error_is_actionable() {
        let (_dir, state) = test_state().await;
        let ctx = CapContext::from(&state);
        let err = ExportCitations::run(
            &ctx,
            ExportCitationsInput {
                format: "apa".to_string(),
                paper_id: Some("https://example.org/missing/1".to_string()),
                collection_id: None,
                paper: None,
            },
        )
        .await
        .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("tidak ditemukan di penyimpanan lokal"));
        assert!(message.contains("Jalankan ulang pencarian"));
        assert!(!message.starts_with("tidak ditemukan:"));
    }

    #[tokio::test]
    async fn empty_metadata_error_explains_what_is_missing() {
        let (_dir, state) = test_state().await;
        let ctx = CapContext::from(&state);
        let err = ExportCitations::run(
            &ctx,
            ExportCitationsInput {
                format: "apa".to_string(),
                paper_id: None,
                collection_id: None,
                paper: Some(Paper::default()),
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Metadata artikel tidak lengkap"));
    }
}

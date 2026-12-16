// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use sqlx::{MySqlPool, Row};
use uuid::Uuid;

use crate::AppState;
use crate::crossref;
use crate::errors::AppError;
use crate::ingestion;
use crate::models::{Collection, Paper, Source};
use crate::papers;
use crate::search;
use crate::store;

const COLLECTION_NAME_MAX: usize = 255;

fn clean_name(raw: &str) -> Result<String, AppError> {
    let name = raw.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "nama koleksi tidak boleh kosong".to_string(),
        ));
    }
    if name.chars().count() > COLLECTION_NAME_MAX {
        return Err(AppError::BadRequest(
            "nama koleksi terlalu panjang".to_string(),
        ));
    }
    Ok(name)
}

fn collection_from_row(row: &sqlx::mysql::MySqlRow) -> Result<Collection, AppError> {
    Ok(Collection {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn list_collections(pool: &MySqlPool) -> Result<Vec<Collection>, AppError> {
    let rows = sqlx::query(
        "SELECT id, name, \
         DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at, \
         DATE_FORMAT(updated_at, '%Y-%m-%dT%H:%i:%s') AS updated_at \
         FROM collections ORDER BY updated_at DESC, name",
    )
        .fetch_all(pool)
        .await?;
    rows.iter().map(collection_from_row).collect()
}

pub async fn get_collection(
    pool: &MySqlPool,
    id: &str,
) -> Result<Option<Collection>, AppError> {
    let row = sqlx::query(
        "SELECT id, name, \
         DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at, \
         DATE_FORMAT(updated_at, '%Y-%m-%dT%H:%i:%s') AS updated_at \
         FROM collections WHERE id = ?",
    )
        .bind(id)
        .fetch_optional(pool)
        .await?;
    row.as_ref().map(collection_from_row).transpose()
}

async fn require_collection(pool: &MySqlPool, id: &str) -> Result<Collection, AppError> {
    get_collection(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("koleksi {id} tidak ditemukan")))
}

async fn name_taken(pool: &MySqlPool, name: &str, exclude_id: Option<&str>) -> Result<bool, AppError> {
    let count: i64 = match exclude_id {
        Some(id) => {
            sqlx::query_scalar(
                "SELECT CAST(COUNT(*) AS SIGNED) FROM collections WHERE name = ? AND id <> ?",
            )
            .bind(name)
            .bind(id)
            .fetch_one(pool)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT CAST(COUNT(*) AS SIGNED) FROM collections WHERE name = ?",
            )
            .bind(name)
            .fetch_one(pool)
            .await?
        }
    };
    Ok(count > 0)
}

pub async fn create_collection(pool: &MySqlPool, raw_name: &str) -> Result<Collection, AppError> {
    let name = clean_name(raw_name)?;
    if name_taken(pool, &name, None).await? {
        return Err(AppError::BadRequest(format!(
            "koleksi bernama \"{name}\" sudah ada"
        )));
    }
    let id = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO collections (id, name) VALUES (?, ?)")
        .bind(&id)
        .bind(&name)
        .execute(pool)
        .await?;
    require_collection(pool, &id).await
}

pub async fn rename_collection(
    pool: &MySqlPool,
    id: &str,
    raw_name: &str,
) -> Result<Collection, AppError> {
    require_collection(pool, id).await?;
    let name = clean_name(raw_name)?;
    if name_taken(pool, &name, Some(id)).await? {
        return Err(AppError::BadRequest(format!(
            "koleksi bernama \"{name}\" sudah ada"
        )));
    }
    sqlx::query("UPDATE collections SET name = ? WHERE id = ?")
        .bind(&name)
        .bind(id)
        .execute(pool)
        .await?;
    require_collection(pool, id).await
}

pub async fn delete_collection(pool: &MySqlPool, id: &str) -> Result<(), AppError> {
    let result = sqlx::query("DELETE FROM collections WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("koleksi {id} tidak ditemukan")));
    }
    Ok(())
}

pub async fn add_paper(
    pool: &MySqlPool,
    collection_id: &str,
    paper_id: &str,
) -> Result<(), AppError> {
    require_collection(pool, collection_id).await?;
    if store::get_paper(pool, paper_id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "paper {paper_id} tidak ditemukan"
        )));
    }
    sqlx::query(
        "INSERT INTO collection_papers (collection_id, paper_id) VALUES (?, ?) \
         ON DUPLICATE KEY UPDATE added_at = added_at",
    )
    .bind(collection_id)
    .bind(paper_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn remove_paper(
    pool: &MySqlPool,
    collection_id: &str,
    paper_id: &str,
) -> Result<(), AppError> {
    require_collection(pool, collection_id).await?;
    let result = sqlx::query(
        "DELETE FROM collection_papers WHERE collection_id = ? AND paper_id = ?",
    )
    .bind(collection_id)
    .bind(paper_id)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "paper tidak ada di koleksi tersebut".to_string(),
        ));
    }
    Ok(())
}

pub async fn list_collection_papers(
    pool: &MySqlPool,
    collection_id: &str,
) -> Result<Vec<Paper>, AppError> {
    require_collection(pool, collection_id).await?;
    let rows = sqlx::query(
        "SELECT p.id, p.title, p.authors, p.journal, p.year, p.doi, p.abstract, \
         p.pdf_url, p.url, p.source, p.cited_by_count, p.is_preprint, \
         p.abstract_only, p.file_hash \
         FROM papers p JOIN collection_papers cp ON cp.paper_id = p.id \
         WHERE cp.collection_id = ? ORDER BY cp.added_at DESC, p.title",
    )
    .bind(collection_id)
    .fetch_all(pool)
    .await?;
    rows.iter().map(store::paper_from_row).collect()
}

/// Save a paper with a free PDF URL into a collection, reusing cached chunks
/// when the PDF was already ingested.
pub async fn save_paper_to_collection(
    state: &AppState,
    collection_id: &str,
    mut paper: Paper,
) -> Result<Paper, AppError> {
    require_collection(&state.db, collection_id).await?;
    search::ensure_paper_id(&mut paper);
    let paper_id = paper
        .id
        .clone()
        .ok_or_else(|| AppError::Internal("paper tanpa id".to_string()))?;
    let stored = store::get_paper(&state.db, &paper_id).await?;
    let already = store::paper_ingested(&state.db, &paper_id, state.embed.model()).await?;
    if already
        && stored
            .as_ref()
            .is_some_and(|existing| !existing.abstract_only && existing.file_hash.is_some())
    {
        if let Some(existing) = stored {
            paper = existing;
        }
    } else {
        let url = paper
            .pdf_url
            .clone()
            .filter(|url| !url.trim().is_empty())
            .ok_or_else(|| {
                AppError::BadRequest(
                    "paper ini tidak memiliki PDF gratis; gunakan unggah PDF".to_string(),
                )
            })?;
        ingestion::ingest_pdf_url(
            &state.http,
            std::path::Path::new(&state.config.data_dir),
            &state.db,
            &state.embed,
            &state.converter,
            &mut paper,
            &url,
        )
        .await?;
    }
    add_paper(&state.db, collection_id, &paper_id).await?;
    let refreshed = store::get_paper(&state.db, &paper_id).await?;
    Ok(refreshed.unwrap_or(paper))
}

#[derive(Debug, Default)]
pub struct UploadFields {
    pub paper: Option<Paper>,
    pub doi: Option<String>,
    pub title: Option<String>,
    pub authors: Option<Vec<String>>,
    pub year: Option<i32>,
    pub journal: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UploadOutcome {
    pub paper: Paper,
    pub warnings: Vec<String>,
}

fn fill_missing(target: &mut Paper, source: &Paper) {
    if target.title.trim().is_empty() {
        target.title = source.title.clone();
    }
    if target.authors.is_empty() {
        target.authors = source.authors.clone();
    }
    if target.journal.is_none() {
        target.journal = source.journal.clone();
    }
    if target.year.is_none() {
        target.year = source.year;
    }
    if target.doi.is_none() {
        target.doi = source.doi.clone();
    }
    if target.abstract_text.is_none() {
        target.abstract_text = source.abstract_text.clone();
    }
    if target.pdf_url.is_none() {
        target.pdf_url = source.pdf_url.clone();
    }
    if target.url.is_none() {
        target.url = source.url.clone();
    }
}

/// Upload a user PDF into a collection. Metadata comes from the form, from an
/// existing paper when the DOI matches, or from Crossref for a DOI-only upload.
pub async fn upload_pdf_to_collection(
    state: &AppState,
    collection_id: &str,
    fields: UploadFields,
    bytes: &[u8],
) -> Result<UploadOutcome, AppError> {
    require_collection(&state.db, collection_id).await?;
    let from_paper = fields.paper.is_some();
    let mut paper = fields.paper.unwrap_or_else(|| Paper {
        source: Source::Upload,
        ..Paper::default()
    });
    if let Some(title) = fields.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        paper.title = title.to_string();
    }
    if let Some(authors) = fields.authors.filter(|authors| !authors.is_empty()) {
        paper.authors = authors;
    }
    if let Some(year) = fields.year {
        paper.year = Some(year);
    }
    if let Some(journal) = fields.journal.as_deref().map(str::trim).filter(|j| !j.is_empty()) {
        paper.journal = Some(journal.to_string());
    }
    if let Some(doi) = fields.doi.as_deref().and_then(papers::normalize_doi) {
        paper.doi = Some(doi);
    }
    let mut warnings = Vec::new();
    if let Some(doi) = paper.doi.clone() {
        if !from_paper || paper.title.trim().is_empty() {
            match crossref::lookup_doi(
                &state.http,
                &state.config.crossref_base_url,
                &doi,
                &state.config.contact_email,
            )
            .await
            {
                Ok(Some(metadata)) => fill_missing(&mut paper, &metadata),
                Ok(None) => warnings.push(format!("DOI {doi} tidak ditemukan di Crossref")),
                Err(err) => warnings.push(format!("metadata Crossref gagal diambil: {err}")),
            }
        }
        if !from_paper
            && paper.id.is_none()
            && let Some(existing_id) = store::find_paper_id_by_doi(&state.db, &doi).await?
        {
            if let Some(existing) = store::get_paper(&state.db, &existing_id).await? {
                fill_missing(&mut paper, &existing);
                paper.source = existing.source;
            }
            paper.id = Some(existing_id);
        }
    }
    if paper.title.trim().is_empty() {
        return Err(AppError::BadRequest(
            "judul paper wajib diisi atau gunakan DOI yang valid".to_string(),
        ));
    }
    search::ensure_paper_id(&mut paper);
    ingestion::ingest_pdf_bytes(
        std::path::Path::new(&state.config.data_dir),
        &state.db,
        &state.embed,
        &state.converter,
        &mut paper,
        bytes,
    )
    .await?;
    let paper_id = paper
        .id
        .clone()
        .ok_or_else(|| AppError::Internal("paper tanpa id".to_string()))?;
    add_paper(&state.db, collection_id, &paper_id).await?;
    let refreshed = store::get_paper(&state.db, &paper_id).await?;
    Ok(UploadOutcome {
        paper: refreshed.unwrap_or(paper),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
    use std::str::FromStr;

    async fn test_pool() -> Option<MySqlPool> {
        let read = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let url = read("DATABASE_URL").or_else(|| {
            dotenvy::dotenv().ok();
            read("DATABASE_URL")
        })?;
        let options = MySqlConnectOptions::from_str(&url)
            .ok()?
            .database("citeseek_test");
        let pool = MySqlPoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .ok()?;
        for statement in crate::db::SCHEMA {
            sqlx::raw_sql(*statement).execute(&pool).await.ok()?;
        }
        Some(pool)
    }

    #[tokio::test]
    async fn collection_crud_and_membership_round_trip() {
        let Some(pool) = test_pool().await else {
            eprintln!("tes koleksi dilewati: DATABASE_URL belum diisi");
            return;
        };
        let suffix = Uuid::new_v4().simple().to_string();
        let paper_id = format!("col-paper-{suffix}");
        sqlx::query(
            "INSERT INTO papers (id, title, authors, source) VALUES (?, 'Paper Koleksi', '[]', 'openalex')",
        )
        .bind(&paper_id)
        .execute(&pool)
        .await
        .unwrap();
        let name = format!("Topik {suffix}");
        let collection = create_collection(&pool, &name).await.unwrap();
        assert_eq!(collection.name, name);
        let renamed = rename_collection(&pool, &collection.id, &format!("{name} baru"))
            .await
            .unwrap();
        assert_eq!(renamed.name, format!("{name} baru"));
        add_paper(&pool, &collection.id, &paper_id).await.unwrap();
        add_paper(&pool, &collection.id, &paper_id).await.unwrap();
        let papers = list_collection_papers(&pool, &collection.id).await.unwrap();
        assert_eq!(papers.len(), 1);
        assert_eq!(papers[0].id.as_deref(), Some(paper_id.as_str()));
        remove_paper(&pool, &collection.id, &paper_id).await.unwrap();
        assert!(list_collection_papers(&pool, &collection.id).await.unwrap().is_empty());
        delete_collection(&pool, &collection.id).await.unwrap();
        assert!(get_collection(&pool, &collection.id).await.unwrap().is_none());
        sqlx::query("DELETE FROM papers WHERE id = ?")
            .bind(&paper_id)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
}

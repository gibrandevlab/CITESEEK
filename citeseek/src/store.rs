// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::errors::AppError;
use crate::models::{Chunk, Job, JobStatus, Paper, Source};
use crate::vector::{decode_vector, encode_vector};

#[derive(Debug, Clone)]
pub struct NewChunk {
    pub page: Option<i32>,
    pub chunk_index: i64,
    pub text: String,
    pub is_abstract: bool,
}

#[derive(Debug, Clone)]
pub struct StoredChunk {
    pub chunk: Chunk,
    pub vector: Vec<f32>,
}

pub(crate) fn paper_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<Paper, AppError> {
    let authors_raw: String = row.try_get("authors")?;
    let authors: Vec<String> = serde_json::from_str(&authors_raw).unwrap_or_default();
    let source_raw: String = row.try_get("source")?;
    let cited: Option<i64> = row.try_get("cited_by_count")?;
    Ok(Paper {
        id: Some(row.try_get::<String, _>("id")?),
        title: row.try_get("title")?,
        authors,
        journal: row.try_get("journal")?,
        year: row.try_get("year")?,
        doi: row.try_get("doi")?,
        abstract_text: row.try_get("abstract")?,
        pdf_url: row.try_get("pdf_url")?,
        url: row.try_get("url")?,
        source: Source::from_db(&source_raw).unwrap_or(Source::OpenAlex),
        cited_by_count: cited.and_then(|value| u32::try_from(value).ok()),
        is_preprint: row.try_get::<bool, _>("is_preprint")?,
        abstract_only: row.try_get::<bool, _>("abstract_only")?,
        file_hash: row.try_get("file_hash")?,
        pdf_rel_path: row.try_get("pdf_rel_path")?,
        language: row.try_get("language")?,
        similarity: None,
    })
}

pub async fn get_paper(pool: &SqlitePool, paper_id: &str) -> Result<Option<Paper>, AppError> {
    let row = sqlx::query(
        "SELECT id, title, authors, journal, year, doi, abstract, pdf_url, url, source, \
         cited_by_count, is_preprint, abstract_only, file_hash, pdf_rel_path, language \
         FROM papers WHERE id = ?",
    )
    .bind(paper_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => Ok(Some(paper_from_row(&row)?)),
        None => Ok(None),
    }
}

pub async fn collection_contains_paper(
    pool: &SqlitePool,
    collection_id: &str,
    paper_id: &str,
) -> Result<bool, AppError> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM collection_papers WHERE collection_id = ? AND paper_id = ? LIMIT 1",
    )
    .bind(collection_id)
    .bind(paper_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// Find the local id of a paper already stored with this normalized DOI.
pub async fn find_paper_id_by_doi(
    pool: &SqlitePool,
    doi: &str,
) -> Result<Option<String>, AppError> {
    let id: Option<String> =
        sqlx::query_scalar("SELECT id FROM papers WHERE LOWER(doi) = LOWER(?) LIMIT 1")
            .bind(doi)
            .fetch_optional(pool)
            .await?;
    Ok(id)
}

async fn upsert_paper_conn(
    conn: &mut sqlx::SqliteConnection,
    paper: &Paper,
) -> Result<(), AppError> {
    let id = paper
        .id
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("paper tanpa id tidak dapat disimpan".to_string()))?;
    let authors = serde_json::to_string(&paper.authors)?;
    let cited = paper.cited_by_count.map(i64::from);
    sqlx::query(
        "INSERT INTO papers (id, title, authors, journal, year, doi, abstract, pdf_url, url, \
         source, cited_by_count, is_preprint, abstract_only, file_hash, pdf_rel_path, language) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, authors = excluded.authors, \
         journal = excluded.journal, year = excluded.year, doi = excluded.doi, \
         abstract = excluded.abstract, pdf_url = excluded.pdf_url, url = excluded.url, \
         source = excluded.source, cited_by_count = excluded.cited_by_count, \
         is_preprint = excluded.is_preprint, abstract_only = excluded.abstract_only, \
         file_hash = excluded.file_hash, \
         pdf_rel_path = COALESCE(excluded.pdf_rel_path, papers.pdf_rel_path), \
         language = COALESCE(excluded.language, papers.language)",
    )
    .bind(id)
    .bind(&paper.title)
    .bind(authors)
    .bind(&paper.journal)
    .bind(paper.year)
    .bind(&paper.doi)
    .bind(&paper.abstract_text)
    .bind(&paper.pdf_url)
    .bind(&paper.url)
    .bind(paper.source.as_str())
    .bind(cited)
    .bind(paper.is_preprint)
    .bind(paper.abstract_only)
    .bind(&paper.file_hash)
    .bind(&paper.pdf_rel_path)
    .bind(&paper.language)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn upsert_paper(pool: &SqlitePool, paper: &Paper) -> Result<(), AppError> {
    let mut conn = pool.acquire().await?;
    upsert_paper_conn(&mut conn, paper).await
}

/// Store several papers atomically. Used after a search so every result shown
/// to the user can later be exported by its opaque id (URLs, OAI identifiers,
/// or local hashes), even though search results otherwise only exist in the
/// response snapshot.
pub async fn upsert_papers(pool: &SqlitePool, papers: &[Paper]) -> Result<(), AppError> {
    if papers.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for paper in papers {
        upsert_paper_conn(&mut tx, paper).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Whether this paper already has chunks embedded with the current model.
pub async fn paper_ingested(
    pool: &SqlitePool,
    paper_id: &str,
    model: &str,
) -> Result<bool, AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chunks c \
         JOIN embeddings e ON e.chunk_id = c.id \
         WHERE c.paper_id = ? AND e.model = ?",
    )
    .bind(paper_id)
    .bind(model)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

/// Load vectors previously computed for a file hash, ordered by chunk index, so
/// a second paper pointing at the same PDF never triggers another embedding
/// request for that file.
pub async fn load_file_vectors(
    pool: &SqlitePool,
    file_hash: &str,
    model: &str,
) -> Result<Vec<(i64, Vec<f32>)>, AppError> {
    let rows = sqlx::query(
        "SELECT c.chunk_index, e.vector FROM embeddings e \
         JOIN chunks c ON c.id = e.chunk_id \
         WHERE e.file_hash = ? AND e.model = ? ORDER BY c.chunk_index",
    )
    .bind(file_hash)
    .bind(model)
    .fetch_all(pool)
    .await?;
    let mut vectors = Vec::with_capacity(rows.len());
    for row in rows {
        let chunk_index: i64 = row.try_get("chunk_index")?;
        let raw: Vec<u8> = row.try_get("vector")?;
        vectors.push((chunk_index, decode_vector(&raw)));
    }
    Ok(vectors)
}

/// Replace a paper's chunks and embeddings in one short database transaction.
pub async fn save_paper_chunks(
    pool: &SqlitePool,
    paper: &Paper,
    file_hash: &str,
    model: &str,
    chunks: &[NewChunk],
    vectors: &[Vec<f32>],
) -> Result<(), AppError> {
    let paper_id = paper
        .id
        .as_deref()
        .ok_or_else(|| AppError::BadRequest("paper tanpa id tidak dapat disimpan".to_string()))?;
    if chunks.len() != vectors.len() {
        return Err(AppError::Internal(format!(
            "jumlah chunk {} tidak cocok dengan jumlah vektor {}",
            chunks.len(),
            vectors.len()
        )));
    }
    if let Some(first) = vectors.first()
        && vectors.iter().any(|vector| vector.len() != first.len())
    {
        return Err(AppError::InvalidResponse(
            "vektor dengan dimensi berbeda tidak boleh dicampur dalam satu index".to_string(),
        ));
    }
    upsert_paper(pool, paper).await?;
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM chunks WHERE paper_id = ?")
        .bind(paper_id)
        .execute(&mut *tx)
        .await?;
    for (chunk, vector) in chunks.iter().zip(vectors.iter()) {
        let result = sqlx::query(
            "INSERT INTO chunks (paper_id, page, chunk_index, text, is_abstract) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(paper_id)
        .bind(chunk.page)
        .bind(chunk.chunk_index)
        .bind(&chunk.text)
        .bind(chunk.is_abstract)
        .execute(&mut *tx)
        .await?;
        let chunk_id = result.last_insert_rowid();
        let encoded = encode_vector(vector);
        sqlx::query(
            "INSERT INTO embeddings (file_hash, model, chunk_id, vector) VALUES (?, ?, ?, ?)",
        )
        .bind(file_hash)
        .bind(model)
        .bind(chunk_id)
        .bind(encoded)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Load chunks and their vectors for the selected papers only.
pub async fn load_chunks_with_vectors(
    pool: &SqlitePool,
    paper_ids: &[String],
    model: &str,
) -> Result<Vec<StoredChunk>, AppError> {
    let mut stored = Vec::new();
    for paper_id in paper_ids {
        let rows = sqlx::query(
            "SELECT c.id, c.paper_id, c.page, c.chunk_index, c.text, c.is_abstract, e.vector \
             FROM chunks c JOIN embeddings e ON e.chunk_id = c.id \
             WHERE c.paper_id = ? AND e.model = ? ORDER BY c.chunk_index",
        )
        .bind(paper_id)
        .bind(model)
        .fetch_all(pool)
        .await?;
        for row in rows {
            let raw: Vec<u8> = row.try_get("vector")?;
            stored.push(StoredChunk {
                chunk: Chunk {
                    id: row.try_get("id")?,
                    paper_id: row.try_get("paper_id")?,
                    page: row.try_get("page")?,
                    chunk_index: row.try_get("chunk_index")?,
                    text: row.try_get("text")?,
                    is_abstract: row.try_get::<bool, _>("is_abstract")?,
                },
                vector: decode_vector(&raw),
            });
        }
    }
    Ok(stored)
}

/// Load only full-text chunks (`is_abstract = 0`) that belong to papers in the
/// active collection, with vectors produced by `model`.
pub async fn load_fulltext_chunks_for_collection(
    pool: &SqlitePool,
    collection_id: &str,
    model: &str,
) -> Result<Vec<StoredChunk>, AppError> {
    let rows = sqlx::query(
        "SELECT c.id, c.paper_id, c.page, c.chunk_index, c.text, c.is_abstract, e.vector \
         FROM chunks c \
         JOIN embeddings e ON e.chunk_id = c.id \
         JOIN collection_papers cp ON cp.paper_id = c.paper_id \
         WHERE cp.collection_id = ? AND e.model = ? AND c.is_abstract = 0 \
         ORDER BY c.paper_id, c.chunk_index, c.id",
    )
    .bind(collection_id)
    .bind(model)
    .fetch_all(pool)
    .await?;
    let mut stored = Vec::with_capacity(rows.len());
    for row in rows {
        let raw: Vec<u8> = row.try_get("vector")?;
        stored.push(StoredChunk {
            chunk: Chunk {
                id: row.try_get("id")?,
                paper_id: row.try_get("paper_id")?,
                page: row.try_get("page")?,
                chunk_index: row.try_get("chunk_index")?,
                text: row.try_get("text")?,
                is_abstract: row.try_get::<bool, _>("is_abstract")?,
            },
            vector: decode_vector(&raw),
        });
    }
    Ok(stored)
}

/// Number of full-text vectors in a collection produced by any model other
/// than `model`.
pub async fn count_fulltext_vectors_with_other_model(
    pool: &SqlitePool,
    collection_id: &str,
    model: &str,
) -> Result<i64, AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM chunks c \
         JOIN embeddings e ON e.chunk_id = c.id \
         JOIN collection_papers cp ON cp.paper_id = c.paper_id \
         WHERE cp.collection_id = ? AND e.model <> ? AND c.is_abstract = 0",
    )
    .bind(collection_id)
    .bind(model)
    .fetch_one(pool)
    .await?;
    Ok(count)
}

pub async fn create_job(pool: &SqlitePool, kind: &str) -> Result<String, AppError> {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO jobs (id, kind, status, message) VALUES (?, ?, 'queued', 'menunggu')",
    )
    .bind(&id)
    .bind(kind)
    .execute(pool)
    .await?;
    Ok(id)
}

pub async fn update_job(
    pool: &SqlitePool,
    id: &str,
    status: JobStatus,
    message: &str,
) -> Result<(), AppError> {
    sqlx::query("UPDATE jobs SET status = ?, message = ?, error = NULL WHERE id = ?")
        .bind(status.as_str())
        .bind(message)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn fail_job(
    pool: &SqlitePool,
    id: &str,
    message: &str,
    error: &str,
) -> Result<(), AppError> {
    sqlx::query("UPDATE jobs SET status = 'failed', message = ?, error = ? WHERE id = ?")
        .bind(message)
        .bind(error)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn finish_job(
    pool: &SqlitePool,
    id: &str,
    message: &str,
    result_json: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE jobs SET status = 'done', message = ?, error = NULL, result_json = ? WHERE id = ?",
    )
    .bind(message)
    .bind(result_json)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_job(pool: &SqlitePool, id: &str) -> Result<Option<Job>, AppError> {
    let row = sqlx::query(
        "SELECT id, kind, status, message, error, result_json, \
         strftime('%Y-%m-%dT%H:%M:%S', created_at) AS created_at, \
         strftime('%Y-%m-%dT%H:%M:%S', updated_at) AS updated_at \
         FROM jobs WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let status_raw: String = row.try_get("status")?;
    Ok(Some(Job {
        id: row.try_get("id")?,
        kind: row.try_get("kind")?,
        status: JobStatus::from_db(&status_raw).unwrap_or(JobStatus::Failed),
        message: row.try_get("message")?,
        error: row.try_get("error")?,
        result_json: row.try_get("result_json")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    }))
}

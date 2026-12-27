// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Persisted search/chat sessions stored in the existing `history` table.
//!
//! A session is created (status `running`) when work starts and updated with
//! a full snapshot when it finishes (`done` / `partial`) or fails (`failed`).
//! Old history rows have NULL `results_json` and remain readable.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::answer::SourceGroup;
use crate::chat::{ChatRequest, ChatResponse, RankedChunk};
use crate::errors::AppError;
use crate::history;
use crate::models::{Filters, HistoryEntry, Paper};
use crate::search::{SearchRequest, SearchResponse};

pub const TITLE_MAX_CHARS: usize = 80;

/// Default session title: the question collapsed to one line and truncated.
pub fn title_from_question(question: &str) -> String {
    let collapsed = question.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "(tanpa pertanyaan)".to_string();
    }
    if collapsed.chars().count() <= TITLE_MAX_CHARS {
        return collapsed;
    }
    let mut title: String = collapsed.chars().take(TITLE_MAX_CHARS - 1).collect();
    title.push('…');
    title
}

pub fn display_title(entry: &HistoryEntry) -> String {
    entry
        .session_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| title_from_question(&entry.question))
}

fn entry_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<HistoryEntry, AppError> {
    Ok(HistoryEntry {
        id: row.try_get("id")?,
        collection_id: row.try_get("collection_id")?,
        kind: row.try_get("kind")?,
        question: row.try_get("question")?,
        answer: row.try_get("answer")?,
        sources_json: row.try_get("sources_json")?,
        filters_json: row.try_get("filters_json")?,
        llm_model: row.try_get("llm_model")?,
        embed_model: row.try_get("embed_model")?,
        paper_ids_json: row.try_get("paper_ids_json")?,
        created_at: row.try_get("created_at")?,
        session_title: row.try_get("session_title")?,
        status: row.try_get("status")?,
        results_json: row.try_get("results_json")?,
    })
}

const SESSION_COLUMNS: &str = "id, collection_id, kind, question, answer, sources_json, \
    filters_json, llm_model, embed_model, paper_ids_json, session_title, status, \
    results_json, strftime('%Y-%m-%dT%H:%M:%S', created_at) AS created_at";

/// Insert a new session row at the start of a search/chat. The id is returned
/// to callers immediately so progress can be correlated and the work can be
/// persisted even if the client disconnects.
#[allow(clippy::too_many_arguments)]
pub async fn create_session(
    pool: &SqlitePool,
    kind: &str,
    question: &str,
    collection_id: Option<&str>,
    filters_json: Option<&str>,
    llm_model: Option<&str>,
    embed_model: Option<&str>,
) -> Result<String, AppError> {
    let id = Uuid::new_v4().to_string();
    let title = title_from_question(question);
    sqlx::query(
        "INSERT INTO history (id, collection_id, kind, question, answer, sources_json, \
         filters_json, llm_model, embed_model, paper_ids_json, session_title, status) \
         VALUES (?, ?, ?, ?, '', '[]', ?, ?, ?, '[]', ?, 'running')",
    )
    .bind(&id)
    .bind(collection_id)
    .bind(kind)
    .bind(question)
    .bind(filters_json)
    .bind(llm_model)
    .bind(embed_model)
    .bind(title)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Persist the final (or partial) snapshot of a session.
#[allow(clippy::too_many_arguments)]
pub async fn complete_session(
    pool: &SqlitePool,
    id: &str,
    status: &str,
    answer: &str,
    sources_json: &str,
    paper_ids: &[String],
    filters_json: Option<&str>,
    llm_model: Option<&str>,
    embed_model: Option<&str>,
    results_json: Option<&str>,
) -> Result<(), AppError> {
    let paper_ids_json = serde_json::to_string(&history::normalize_paper_ids(paper_ids))?;
    sqlx::query(
        "UPDATE history SET status = ?, answer = ?, sources_json = ?, \
         filters_json = COALESCE(?, filters_json), llm_model = COALESCE(?, llm_model), \
         embed_model = COALESCE(?, embed_model), paper_ids_json = ?, results_json = ? \
         WHERE id = ?",
    )
    .bind(status)
    .bind(answer)
    .bind(sources_json)
    .bind(filters_json)
    .bind(llm_model)
    .bind(embed_model)
    .bind(paper_ids_json)
    .bind(results_json)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Mark a session as failed midway, keeping whatever partial state exists.
pub async fn fail_session(pool: &SqlitePool, id: &str, error: &str) -> Result<(), AppError> {
    let results_json = serde_json::json!({ "error": error }).to_string();
    sqlx::query("UPDATE history SET status = 'failed', results_json = ? WHERE id = ?")
        .bind(results_json)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionSummary {
    pub id: String,
    pub kind: String,
    pub kind_label: String,
    pub title: String,
    pub question: String,
    pub status: String,
    pub collection_id: Option<String>,
    pub created_at: String,
    pub result_count: usize,
    pub has_results: bool,
}

fn result_count(entry: &HistoryEntry) -> usize {
    if let Some(raw) = &entry.results_json
        && let Ok(value) = serde_json::from_str::<Value>(raw)
    {
        if let Some(count) = value.get("result_count").and_then(Value::as_u64) {
            return count as usize;
        }
        for key in ["results", "ranked"] {
            if let Some(items) = value.get(key).and_then(Value::as_array) {
                return items.len();
            }
        }
    }
    serde_json::from_str::<Vec<String>>(&entry.paper_ids_json)
        .map(|ids| ids.len())
        .unwrap_or(0)
}

fn summary_from_entry(entry: HistoryEntry) -> SessionSummary {
    SessionSummary {
        title: display_title(&entry),
        kind_label: history::kind_label(&entry.kind).to_string(),
        result_count: result_count(&entry),
        has_results: entry.results_json.is_some(),
        id: entry.id,
        kind: entry.kind,
        question: entry.question,
        status: entry.status,
        collection_id: entry.collection_id,
        created_at: entry.created_at,
    }
}

/// List search and chat sessions newest first, optionally filtered by kind
/// and/or collection, with limit/offset pagination.
pub async fn list_sessions(
    pool: &SqlitePool,
    kind: Option<&str>,
    collection_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<SessionSummary>, AppError> {
    let query = format!(
        "SELECT {SESSION_COLUMNS} FROM history \
         WHERE (? IS NULL OR kind = ?) AND (? IS NULL OR collection_id = ?) \
         ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(query))
        .bind(kind)
        .bind(kind)
        .bind(collection_id)
        .bind(collection_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(pool)
        .await?;
    let mut sessions = Vec::with_capacity(rows.len());
    for row in &rows {
        sessions.push(summary_from_entry(entry_from_row(row)?));
    }
    Ok(sessions)
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionDetail {
    pub id: String,
    pub kind: String,
    pub kind_label: String,
    pub title: String,
    pub question: String,
    pub status: String,
    pub collection_id: Option<String>,
    pub created_at: String,
    pub answer: String,
    pub sources: Value,
    pub paper_ids: Value,
    pub filters: Option<Value>,
    pub llm_model: Option<String>,
    pub embed_model: Option<String>,
    /// Parsed `results_json` snapshot (search results or chat transcript);
    /// `null` for legacy history rows.
    pub results: Option<Value>,
    pub has_results: bool,
}

fn detail_from_entry(entry: HistoryEntry) -> SessionDetail {
    let sources: Value =
        serde_json::from_str(&entry.sources_json).unwrap_or_else(|_| Value::Array(Vec::new()));
    let paper_ids: Value =
        serde_json::from_str(&entry.paper_ids_json).unwrap_or_else(|_| Value::Array(Vec::new()));
    let filters = entry
        .filters_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());
    let results = entry
        .results_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());
    SessionDetail {
        title: display_title(&entry),
        kind_label: history::kind_label(&entry.kind).to_string(),
        has_results: entry.results_json.is_some(),
        id: entry.id,
        kind: entry.kind,
        question: entry.question,
        status: entry.status,
        collection_id: entry.collection_id,
        created_at: entry.created_at,
        answer: entry.answer,
        sources,
        paper_ids,
        filters,
        llm_model: entry.llm_model,
        embed_model: entry.embed_model,
        results,
    }
}

pub async fn get_session(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<SessionDetail>, AppError> {
    let query = format!("SELECT {SESSION_COLUMNS} FROM history WHERE id = ?");
    let row = sqlx::query(sqlx::AssertSqlSafe(query))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    match row {
        Some(row) => Ok(Some(detail_from_entry(entry_from_row(&row)?))),
        None => Ok(None),
    }
}

/// Find a paper inside persisted search snapshots. Older sessions (created
/// before search results were written to `papers`) still carry full metadata
/// in `results_json`, so citation export can fall back to that snapshot
/// instead of reporting the paper as missing.
pub async fn find_paper_in_snapshots(
    pool: &SqlitePool,
    paper_id: &str,
) -> Result<Option<Paper>, AppError> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT results_json FROM history \
         WHERE kind = 'search' AND results_json IS NOT NULL \
         ORDER BY created_at DESC, id DESC LIMIT 500",
    )
    .fetch_all(pool)
    .await?;
    for raw in rows {
        let Ok(snapshot) = serde_json::from_str::<SearchSnapshot>(&raw) else {
            continue;
        };
        if let Some(item) = snapshot
            .results
            .into_iter()
            .find(|item| item.paper.id.as_deref() == Some(paper_id))
        {
            return Ok(Some(item.paper));
        }
    }
    Ok(None)
}

pub async fn delete_session(pool: &SqlitePool, id: &str) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM history WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn rename_session(
    pool: &SqlitePool,
    id: &str,
    title: &str,
) -> Result<Option<SessionDetail>, AppError> {
    let result = sqlx::query("UPDATE history SET session_title = ? WHERE id = ?")
        .bind(title.trim())
        .bind(id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Ok(None);
    }
    get_session(pool, id).await
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSnapshotResult {
    pub rank: usize,
    /// Cosine similarity from the final embedding re-rank (null when missing).
    pub score: Option<f32>,
    #[serde(flatten)]
    pub paper: Paper,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSnapshot {
    pub kind: String,
    pub question: String,
    pub filters: Filters,
    pub warnings: Vec<String>,
    pub llm_model: Option<String>,
    pub embed_model: Option<String>,
    pub result_count: usize,
    pub results: Vec<SearchSnapshotResult>,
}

pub fn search_snapshot_json(
    request: &SearchRequest,
    response: &SearchResponse,
    llm_model: Option<&str>,
) -> Result<String, AppError> {
    let results: Vec<SearchSnapshotResult> = response
        .papers
        .iter()
        .enumerate()
        .map(|(index, paper)| SearchSnapshotResult {
            rank: index + 1,
            score: paper.similarity,
            paper: paper.clone(),
        })
        .collect();
    let snapshot = SearchSnapshot {
        kind: "search".to_string(),
        question: response.question.clone(),
        filters: request.filters.clone(),
        warnings: response.warnings.clone(),
        llm_model: llm_model.map(str::to_string),
        embed_model: response.embed_model.clone(),
        result_count: results.len(),
        results,
    };
    Ok(serde_json::to_string(&snapshot)?)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSnapshotMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfTarget {
    pub collection_id: String,
    pub doc_id: String,
    pub paper_id: String,
    pub title: String,
    pub page: Option<i32>,
    pub snippet: String,
    pub score: Option<f64>,
    pub rank: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatSnapshot {
    pub kind: String,
    pub collection_id: String,
    pub question: String,
    pub standalone_question: String,
    pub answer: String,
    pub messages: Vec<ChatSnapshotMessage>,
    pub sources: Vec<SourceGroup>,
    pub ranked: Vec<RankedChunk>,
    pub pdf_targets: Vec<PdfTarget>,
    pub warnings: Vec<String>,
    pub reused: bool,
    pub llm_model: Option<String>,
    pub embed_model: Option<String>,
    pub result_count: usize,
}

fn message(role: &str, content: &str) -> ChatSnapshotMessage {
    ChatSnapshotMessage {
        role: role.to_string(),
        content: content.to_string(),
    }
}

pub fn chat_snapshot_json(
    request: &ChatRequest,
    response: &ChatResponse,
    llm_model: Option<&str>,
) -> Result<String, AppError> {
    let mut messages = Vec::new();
    for turn in &request.history {
        if turn.question.trim().is_empty() {
            continue;
        }
        messages.push(message("user", &turn.question));
        messages.push(message("assistant", &turn.answer));
    }
    messages.push(message("user", &response.question));
    messages.push(message("assistant", &response.answer));

    let pdf_targets: Vec<PdfTarget> = if !response.ranked.is_empty() {
        response
            .ranked
            .iter()
            .map(|ranked| PdfTarget {
                collection_id: request.collection_id.clone(),
                doc_id: ranked.paper_id.clone(),
                paper_id: ranked.paper_id.clone(),
                title: ranked.title.clone(),
                page: ranked.page,
                snippet: ranked.snippet.clone(),
                score: Some(ranked.score),
                rank: ranked.rank,
            })
            .collect()
    } else {
        let mut targets = Vec::new();
        for group in &response.sources {
            let Some(doc_id) = group.paper.id.clone() else {
                continue;
            };
            for citation in &group.citations {
                targets.push(PdfTarget {
                    collection_id: request.collection_id.clone(),
                    doc_id: doc_id.clone(),
                    paper_id: doc_id.clone(),
                    title: group.paper.title.clone(),
                    page: citation.page,
                    snippet: citation.text.clone(),
                    score: None,
                    rank: targets.len() + 1,
                });
            }
        }
        targets
    };

    let snapshot = ChatSnapshot {
        kind: "chat".to_string(),
        collection_id: request.collection_id.clone(),
        question: response.question.clone(),
        standalone_question: response.standalone_question.clone(),
        answer: response.answer.clone(),
        messages,
        sources: response.sources.clone(),
        ranked: response.ranked.clone(),
        pdf_targets,
        warnings: response.warnings.clone(),
        reused: response.reused,
        llm_model: llm_model.map(str::to_string),
        embed_model: response.embed_model.clone(),
        result_count: response.ranked.len(),
    };
    Ok(serde_json::to_string(&snapshot)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answer::SourceCitation;
    use crate::chat::RankedChunk;
    use crate::models::Source;
    use wiremock::MockServer;

    async fn test_pool() -> Option<SqlitePool> {
        crate::db::test_pool().await.ok()
    }

    fn sample_paper() -> Paper {
        Paper {
            id: Some("p1".to_string()),
            title: "Kafein dan memori".to_string(),
            authors: vec!["Penulis A".to_string()],
            journal: Some("Jurnal Uji".to_string()),
            year: Some(2025),
            doi: Some("10.9999/test".to_string()),
            abstract_text: Some("Abstrak".to_string()),
            pdf_url: Some("https://example.org/p1.pdf".to_string()),
            url: Some("https://example.org/p1".to_string()),
            source: Source::OpenAlex,
            language: Some("en".to_string()),
            similarity: Some(0.91),
            ..Paper::default()
        }
    }

    #[tokio::test]
    async fn session_create_list_get_rename_delete_round_trip() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let id = create_session(
            &pool,
            "search",
            "Apakah kafein meningkatkan memori kerja?",
            None,
            Some("{}"),
            Some("llm"),
            Some("embed"),
        )
        .await
        .unwrap();
        let listed = list_sessions(&pool, None, None, 100, 0).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(listed[0].status, "running");
        assert_eq!(listed[0].title, "Apakah kafein meningkatkan memori kerja?");

        let renamed = rename_session(&pool, &id, "Judul baru").await.unwrap().unwrap();
        assert_eq!(renamed.title, "Judul baru");

        let by_kind = list_sessions(&pool, Some("chat"), None, 100, 0).await.unwrap();
        assert!(by_kind.is_empty());
        let by_kind = list_sessions(&pool, Some("search"), None, 100, 0).await.unwrap();
        assert_eq!(by_kind.len(), 1);

        assert!(delete_session(&pool, &id).await.unwrap());
        assert!(get_session(&pool, &id).await.unwrap().is_none());
        assert!(!delete_session(&pool, &id).await.unwrap());
        pool.close().await;
    }

    #[tokio::test]
    async fn search_snapshot_round_trip_preserves_links_scores_and_rank() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let request = SearchRequest {
            question: "q".to_string(),
            filters: Filters {
                year_from: Some(2020),
                language: Some("en".to_string()),
                ..Filters::default()
            },
            answer_length: None,
            rerun: false,
        };
        let response = SearchResponse {
            question: "q".to_string(),
            answer: String::new(),
            papers: vec![sample_paper()],
            sources: Vec::new(),
            warnings: vec!["warning".to_string()],
            reused: false,
            embed_model: Some("embed".to_string()),
        };
        let id = create_session(&pool, "search", "q", None, Some("{}"), Some("llm"), Some("embed"))
            .await
            .unwrap();
        let snapshot = search_snapshot_json(&request, &response, Some("llm")).unwrap();
        complete_session(
            &pool,
            &id,
            "done",
            "",
            "[]",
            &["p1".to_string()],
            Some("{}"),
            Some("llm"),
            Some("embed"),
            Some(&snapshot),
        )
        .await
        .unwrap();
        let detail = get_session(&pool, &id).await.unwrap().unwrap();
        assert_eq!(detail.status, "done");
        let results = detail.results.unwrap();
        let item = &results["results"][0];
        assert_eq!(item["rank"], 1);
        assert_eq!(item["score"], 0.91);
        assert_eq!(item["title"], "Kafein dan memori");
        assert_eq!(item["url"], "https://example.org/p1");
        assert_eq!(item["pdf_url"], "https://example.org/p1.pdf");
        assert_eq!(item["doi"], "10.9999/test");
        assert_eq!(item["authors"][0], "Penulis A");
        assert_eq!(item["year"], 2025);
        assert_eq!(item["journal"], "Jurnal Uji");
        assert_eq!(item["abstract"], "Abstrak");
        assert_eq!(item["source"], "open_alex");
        assert_eq!(item["language"], "en");
        assert_eq!(results["filters"]["language"], "en");
        assert_eq!(results["result_count"], 1);
        pool.close().await;
    }

    #[tokio::test]
    async fn chat_snapshot_stores_messages_ranked_and_pdf_targets() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let collection = crate::collections::create_collection(&pool, "Koleksi Chat Uji")
            .await
            .unwrap();
        let chat_request = ChatRequest {
            collection_id: collection.id.clone(),
            message: "Apa temuan utamanya?".to_string(),
            history: vec![crate::chat::ChatTurn {
                question: "Apa isi paper?".to_string(),
                answer: "Membahas memori.".to_string(),
            }],
            answer_length: None,
            rerun: false,
        };
        let chat_response = ChatResponse {
            question: "Apa temuan utamanya?".to_string(),
            standalone_question: "Apa temuan utama paper?".to_string(),
            answer: "Jawaban [S1].".to_string(),
            sources: vec![SourceGroup {
                paper: sample_paper(),
                citations: vec![SourceCitation {
                    key: "S1".to_string(),
                    page: Some(3),
                    is_abstract: false,
                    chunk_index: 0,
                    text: "kutipan".to_string(),
                    label: "[Penulis A, 2025, hlm. 3]".to_string(),
                }],
            }],
            ranked: vec![RankedChunk {
                rank: 1,
                score: 0.8,
                paper_id: "p1".to_string(),
                title: "Kafein dan memori".to_string(),
                page: Some(3),
                chunk_index: 0,
                snippet: "kutipan".to_string(),
                is_abstract: false,
            }],
            warnings: Vec::new(),
            reused: false,
            embed_model: Some("embed".to_string()),
        };
        let id = create_session(
            &pool,
            "chat",
            &chat_request.message,
            Some(&collection.id),
            None,
            Some("llm"),
            Some("embed"),
        )
        .await
        .unwrap();
        let snapshot = chat_snapshot_json(&chat_request, &chat_response, Some("llm")).unwrap();
        complete_session(
            &pool,
            &id,
            "done",
            &chat_response.answer,
            &serde_json::to_string(&chat_response.sources).unwrap(),
            &["p1".to_string()],
            None,
            Some("llm"),
            Some("embed"),
            Some(&snapshot),
        )
        .await
        .unwrap();
        let detail = get_session(&pool, &id).await.unwrap().unwrap();
        let results = detail.results.unwrap();
        assert_eq!(results["messages"].as_array().unwrap().len(), 4);
        assert_eq!(results["messages"][2]["content"], "Apa temuan utamanya?");
        assert_eq!(results["ranked"][0]["score"], 0.8);
        assert_eq!(results["ranked"][0]["page"], 3);
        assert_eq!(results["ranked"][0]["snippet"], "kutipan");
        let target = &results["pdf_targets"][0];
        assert_eq!(target["collection_id"], collection.id);
        assert_eq!(target["doc_id"], "p1");
        assert_eq!(target["page"], 3);
        assert_eq!(target["snippet"], "kutipan");
        pool.close().await;
    }

    #[tokio::test]
    async fn legacy_history_rows_still_list_and_open() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let id = history::save_history(
            &pool,
            history::NewHistory {
                kind: "chat".to_string(),
                collection_id: None,
                question: "Pertanyaan lama yang cukup panjang".to_string(),
                answer: "Jawaban lama".to_string(),
                sources: Vec::new(),
                filters_json: None,
                llm_model: Some("llm".to_string()),
                embed_model: Some("embed".to_string()),
                paper_ids: vec!["p1".to_string()],
            },
        )
        .await
        .unwrap();
        let listed = list_sessions(&pool, None, None, 100, 0).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(listed[0].status, "done");
        assert_eq!(listed[0].title, "Pertanyaan lama yang cukup panjang");
        assert!(!listed[0].has_results);
        let detail = get_session(&pool, &id).await.unwrap().unwrap();
        assert!(detail.results.is_none());
        assert_eq!(detail.answer, "Jawaban lama");
        assert_eq!(detail.paper_ids[0], "p1");
        pool.close().await;
    }

    #[tokio::test]
    async fn reopening_session_does_not_call_embedding_or_llm() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let server = MockServer::start().await;
        let mut paper = sample_paper();
        paper.url = Some(format!("{}/paper", server.uri()));
        paper.pdf_url = Some(format!("{}/paper.pdf", server.uri()));
        let request = SearchRequest {
            question: "q".to_string(),
            filters: Filters::default(),
            answer_length: None,
            rerun: false,
        };
        let response = SearchResponse {
            question: "q".to_string(),
            answer: String::new(),
            papers: vec![paper],
            sources: Vec::new(),
            warnings: Vec::new(),
            reused: false,
            embed_model: Some("embed".to_string()),
        };
        let snapshot = search_snapshot_json(&request, &response, Some("llm")).unwrap();
        let id = create_session(&pool, "search", "q", None, None, None, None)
            .await
            .unwrap();
        complete_session(
            &pool,
            &id,
            "done",
            "",
            "[]",
            &["p1".to_string()],
            None,
            None,
            None,
            Some(&snapshot),
        )
        .await
        .unwrap();
        let detail = get_session(&pool, &id).await.unwrap().unwrap();
        assert_eq!(detail.results.unwrap()["results"][0]["url"], format!("{}/paper", server.uri()));
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "membuka session tidak boleh memanggil API"
        );
        pool.close().await;
    }

    #[test]
    fn titles_are_truncated_from_questions() {
        let long = "a".repeat(200);
        let title = title_from_question(&long);
        assert_eq!(title.chars().count(), TITLE_MAX_CHARS);
        assert!(title.ends_with('…'));
        let collapsed = title_from_question("  satu   dua\n tiga ");
        assert_eq!(collapsed, "satu dua tiga");
    }
}

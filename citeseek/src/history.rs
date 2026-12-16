// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use sqlx::{MySqlPool, Row};
use uuid::Uuid;

use crate::answer::SourceGroup;
use crate::errors::AppError;
use crate::models::HistoryEntry;

/// Canonical representation of the set of papers a stored answer was built
/// from. Order is irrelevant when deciding whether an answer may be reused.
pub fn normalize_paper_ids(ids: &[String]) -> Vec<String> {
    let mut normalized: Vec<String> = ids
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

fn paper_ids_json(ids: &[String]) -> String {
    let normalized = normalize_paper_ids(ids);
    serde_json::to_string(&normalized).unwrap_or_else(|_| "[]".to_string())
}

/// Whether a stored entry can be reused for a new request. All four keys
/// (question, filters, models, paper set) must match exactly.
pub fn matches(
    entry: &HistoryEntry,
    question: &str,
    filters_json: Option<&str>,
    llm_model: &str,
    embed_model: &str,
    paper_ids: &[String],
) -> bool {
    if entry.question.trim() != question.trim() {
        return false;
    }
    if entry.filters_json.as_deref() != filters_json {
        return false;
    }
    if entry.llm_model.as_deref() != Some(llm_model) {
        return false;
    }
    if entry.embed_model.as_deref() != Some(embed_model) {
        return false;
    }
    let stored: Vec<String> = serde_json::from_str(&entry.paper_ids_json).unwrap_or_default();
    normalize_paper_ids(&stored) == normalize_paper_ids(paper_ids)
}

#[derive(Debug, Clone)]
pub struct NewHistory {
    pub kind: String,
    pub collection_id: Option<String>,
    pub question: String,
    pub answer: String,
    pub sources: Vec<SourceGroup>,
    pub filters_json: Option<String>,
    pub llm_model: Option<String>,
    pub embed_model: Option<String>,
    pub paper_ids: Vec<String>,
}

pub async fn save_history(pool: &MySqlPool, entry: NewHistory) -> Result<String, AppError> {
    let id = Uuid::new_v4().to_string();
    let sources_json = serde_json::to_string(&entry.sources)?;
    let paper_ids_json = paper_ids_json(&entry.paper_ids);
    sqlx::query(
        "INSERT INTO history (id, collection_id, kind, question, answer, sources_json, \
         filters_json, llm_model, embed_model, paper_ids_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&entry.collection_id)
    .bind(&entry.kind)
    .bind(&entry.question)
    .bind(&entry.answer)
    .bind(sources_json)
    .bind(&entry.filters_json)
    .bind(&entry.llm_model)
    .bind(&entry.embed_model)
    .bind(paper_ids_json)
    .execute(pool)
    .await?;
    Ok(id)
}

fn history_from_row(row: &sqlx::mysql::MySqlRow) -> Result<HistoryEntry, AppError> {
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
    })
}

/// List history newest first. `collection_id` restricts to chat history of that
/// collection; `kind` optionally restricts to `search` or `chat`.
pub async fn list_history(
    pool: &MySqlPool,
    collection_id: Option<&str>,
    kind: Option<&str>,
) -> Result<Vec<HistoryEntry>, AppError> {
    let columns = "id, collection_id, kind, question, answer, sources_json, \
         filters_json, llm_model, embed_model, paper_ids_json, \
         DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at";
    let rows = match (collection_id, kind) {
        (Some(collection_id), Some(kind)) => {
            let query = format!(
                "SELECT {columns} FROM history WHERE collection_id = ? AND kind = ? \
                 ORDER BY created_at DESC, id DESC LIMIT 200"
            );
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(collection_id)
                .bind(kind)
                .fetch_all(pool)
                .await?
        }
        (Some(collection_id), None) => {
            let query = format!(
                "SELECT {columns} FROM history WHERE collection_id = ? \
                 ORDER BY created_at DESC, id DESC LIMIT 200"
            );
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(collection_id)
                .fetch_all(pool)
                .await?
        }
        (None, Some(kind)) => {
            let query = format!(
                "SELECT {columns} FROM history WHERE kind = ? \
                 ORDER BY created_at DESC, id DESC LIMIT 200"
            );
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(kind)
                .fetch_all(pool)
                .await?
        }
        (None, None) => {
            let query = format!(
                "SELECT {columns} FROM history ORDER BY created_at DESC, id DESC LIMIT 200"
            );
            sqlx::query(sqlx::AssertSqlSafe(query)).fetch_all(pool).await?
        }
    };
    rows.iter().map(history_from_row).collect()
}

/// Most recent stored answer matching every reuse condition, if any.
pub struct ReuseKey<'a> {
    pub collection_id: Option<&'a str>,
    pub kind: &'a str,
    pub question: &'a str,
    pub filters_json: Option<&'a str>,
    pub llm_model: &'a str,
    pub embed_model: &'a str,
    pub paper_ids: &'a [String],
}

pub async fn find_reusable(
    pool: &MySqlPool,
    key: &ReuseKey<'_>,
) -> Result<Option<HistoryEntry>, AppError> {
    let candidates = list_history(pool, key.collection_id, Some(key.kind)).await?;
    for entry in candidates {
        if matches(
            &entry,
            key.question,
            key.filters_json,
            key.llm_model,
            key.embed_model,
            key.paper_ids,
        ) {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

pub fn parse_sources(entry: &HistoryEntry) -> Result<Vec<SourceGroup>, AppError> {
    serde_json::from_str(&entry.sources_json)
        .map_err(|err| AppError::Internal(format!("sources_json riwayat tidak valid: {err}")))
}

/// Display label for a history entry's source kind.
pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "chat" => "Chat",
        "search" => "Pencarian",
        _ => "Lainnya",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answer::SourceCitation;
    use crate::models::Paper;

    fn entry(question: &str, paper_ids: &[&str], llm: &str, embed: &str) -> HistoryEntry {
        HistoryEntry {
            id: "h1".to_string(),
            collection_id: Some("c1".to_string()),
            kind: "chat".to_string(),
            question: question.to_string(),
            answer: "a".to_string(),
            sources_json: "[]".to_string(),
            filters_json: None,
            llm_model: Some(llm.to_string()),
            embed_model: Some(embed.to_string()),
            paper_ids_json: serde_json::to_string(&normalize_paper_ids(
                &paper_ids.iter().map(|id| id.to_string()).collect::<Vec<_>>(),
            ))
            .unwrap(),
            created_at: "2026-01-01T00:00:00".to_string(),
        }
    }

    #[test]
    fn reuse_requires_question_filters_models_and_paper_set() {
        let stored = entry("Apa isinya?", &["p1", "p2"], "llm-a", "embed-a");
        let ids: Vec<String> = vec!["p2".to_string(), "p1".to_string()];
        assert!(matches(&stored, "Apa isinya?", None, "llm-a", "embed-a", &ids));
        assert!(!matches(&stored, "Pertanyaan lain", None, "llm-a", "embed-a", &ids));
        assert!(!matches(&stored, "Apa isinya?", Some("{}"), "llm-a", "embed-a", &ids));
        assert!(!matches(&stored, "Apa isinya?", None, "llm-b", "embed-a", &ids));
        assert!(!matches(&stored, "Apa isinya?", None, "llm-a", "embed-b", &ids));
        assert!(!matches(
            &stored,
            "Apa isinya?",
            None,
            "llm-a",
            "embed-a",
            &["p1".to_string()]
        ));
    }

    #[test]
    fn paper_id_normalization_sorts_and_dedupes() {
        let ids = vec!["b".to_string(), "a".to_string(), "b".to_string(), " ".to_string()];
        assert_eq!(normalize_paper_ids(&ids), vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn sources_parse_round_trip() {
        let sources = vec![SourceGroup {
            paper: Paper {
                id: Some("p1".to_string()),
                title: "T".to_string(),
                ..Paper::default()
            },
            citations: vec![SourceCitation {
                key: "S1".to_string(),
                page: Some(2),
                is_abstract: false,
                chunk_index: 0,
                text: "isi".to_string(),
            }],
        }];
        let entry = HistoryEntry {
            sources_json: serde_json::to_string(&sources).unwrap(),
            ..entry("q", &["p1"], "l", "e")
        };
        let parsed = parse_sources(&entry).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].citations[0].page, Some(2));
    }

    async fn test_pool() -> Option<MySqlPool> {
        use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
        use std::str::FromStr;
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
    async fn history_round_trip_and_reuse_lookup() {
        let Some(pool) = test_pool().await else {
            eprintln!("tes riwayat dilewati: DATABASE_URL belum diisi");
            return;
        };
        let suffix = Uuid::new_v4().simple().to_string();
        let collection = crate::collections::create_collection(
            &pool,
            &format!("Riwayat {suffix}"),
        )
        .await
        .unwrap();
        let sources = vec![SourceGroup {
            paper: Paper {
                id: Some("paper-riwayat".to_string()),
                title: "Paper".to_string(),
                ..Paper::default()
            },
            citations: vec![SourceCitation {
                key: "S1".to_string(),
                page: Some(1),
                is_abstract: false,
                chunk_index: 0,
                text: "isi".to_string(),
            }],
        }];
        let id = save_history(
            &pool,
            NewHistory {
                kind: "chat".to_string(),
                collection_id: Some(collection.id.clone()),
                question: "Apa isi paper?".to_string(),
                answer: "Jawaban [S1]".to_string(),
                sources: sources.clone(),
                filters_json: None,
                llm_model: Some("llm".to_string()),
                embed_model: Some("embed".to_string()),
                paper_ids: vec!["paper-riwayat".to_string()],
            },
        )
        .await
        .unwrap();
        let listed = list_history(&pool, Some(&collection.id), Some("chat"))
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        let found = find_reusable(
            &pool,
            &ReuseKey {
                collection_id: Some(&collection.id),
                kind: "chat",
                question: "Apa isi paper?",
                filters_json: None,
                llm_model: "llm",
                embed_model: "embed",
                paper_ids: &["paper-riwayat".to_string()],
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(found.answer, "Jawaban [S1]");
        assert_eq!(parse_sources(&found).unwrap().len(), 1);
        let changed = find_reusable(
            &pool,
            &ReuseKey {
                collection_id: Some(&collection.id),
                kind: "chat",
                question: "Pertanyaan lain",
                filters_json: None,
                llm_model: "llm",
                embed_model: "embed",
                paper_ids: &["paper-riwayat".to_string()],
            },
        )
        .await
        .unwrap();
        assert!(changed.is_none());
        crate::collections::delete_collection(&pool, &collection.id)
            .await
            .unwrap();
        assert!(list_history(&pool, Some(&collection.id), None).await.unwrap().is_empty());
        pool.close().await;
    }
}

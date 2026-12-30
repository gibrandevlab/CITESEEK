// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::answer::{self, SourceGroup};
use crate::collections;
use crate::errors::AppError;
use crate::history;
use crate::llm::ChatMessage;
use crate::models::{JobStatus, Paper};
use crate::prompts::fill_followup_prompt;
use crate::sessions;
use crate::store;
use crate::vector::{InMemoryVectorStore, VectorHit, VectorRecord, VectorStore};

const MAX_HISTORY_TURNS: usize = 3;
const DEFAULT_ANSWER_LENGTH: &str = "ringkas dan padat";

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatTurn {
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatRequest {
    pub collection_id: String,
    pub message: String,
    #[serde(default)]
    pub history: Vec<ChatTurn>,
    #[serde(default)]
    pub answer_length: Option<String>,
    #[serde(default)]
    pub rerun: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatResponse {
    pub question: String,
    pub standalone_question: String,
    pub answer: String,
    pub sources: Vec<SourceGroup>,
    /// Cosine-ranked full-text chunks retrieved for this question.
    #[serde(default)]
    pub ranked: Vec<RankedChunk>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub reused: bool,
    /// Model used for the query embedding; not part of the wire payload.
    #[serde(skip)]
    pub embed_model: Option<String>,
}

/// One retrieval result ranked by cosine similarity against the chat query.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankedChunk {
    pub rank: usize,
    pub score: f64,
    pub paper_id: String,
    pub title: String,
    pub page: Option<i32>,
    pub chunk_index: i64,
    pub snippet: String,
    pub is_abstract: bool,
}

fn snippet_text(text: &str, max_chars: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let mut snippet: String = normalized.chars().take(max_chars).collect();
    snippet.push('…');
    snippet
}

fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4).max(1)
}

/// Keep evidence in rank order and trim chunk text so the estimated context
/// sent to the LLM fits within `budget_tokens` (roughly 4 chars per token).
fn trim_evidence_to_budget(
    evidence: Vec<answer::EvidenceItem>,
    budget_tokens: usize,
) -> Vec<answer::EvidenceItem> {
    let mut remaining_tokens = budget_tokens;
    let mut kept = Vec::new();
    for mut item in evidence {
        if remaining_tokens == 0 {
            break;
        }
        let tokens = estimate_tokens(&item.chunk.text);
        if tokens <= remaining_tokens {
            remaining_tokens -= tokens;
            kept.push(item);
        } else {
            let max_chars = remaining_tokens * 4;
            item.chunk.text = item.chunk.text.chars().take(max_chars).collect();
            kept.push(item);
            break;
        }
    }
    kept
}

fn ranked_chunks(
    hits: &[VectorHit],
    stored_chunks: &[store::StoredChunk],
    papers_by_id: &HashMap<String, Paper>,
) -> Vec<RankedChunk> {
    let stored_by_id: HashMap<i64, &store::StoredChunk> = stored_chunks
        .iter()
        .map(|stored| (stored.chunk.id, stored))
        .collect();
    let mut ranked = Vec::new();
    for hit in hits {
        let Some(stored) = stored_by_id.get(&hit.chunk_id) else {
            continue;
        };
        let Some(paper) = papers_by_id.get(&stored.chunk.paper_id) else {
            continue;
        };
        ranked.push(RankedChunk {
            rank: ranked.len() + 1,
            score: hit.score,
            paper_id: stored.chunk.paper_id.clone(),
            title: paper.title.clone(),
            page: stored.chunk.page,
            chunk_index: stored.chunk.chunk_index,
            snippet: snippet_text(&stored.chunk.text, 480),
            is_abstract: stored.chunk.is_abstract,
        });
    }
    ranked
}

async fn progress(state: &AppState, job_id: &str, message: &str) {
    if let Err(err) = store::update_job(&state.db, job_id, JobStatus::Running, message).await {
        tracing::warn!(job_id, error = %err, "gagal memperbarui progres job chat");
    }
}

fn non_empty_turns(history: &[ChatTurn]) -> Vec<&ChatTurn> {
    let mut turns: Vec<&ChatTurn> = history
        .iter()
        .filter(|turn| !turn.question.trim().is_empty())
        .collect();
    if turns.len() > MAX_HISTORY_TURNS {
        turns.drain(..turns.len() - MAX_HISTORY_TURNS);
    }
    turns
}

async fn rewrite_followup(
    state: &AppState,
    history: &[ChatTurn],
    message: &str,
) -> Result<String, AppError> {
    let turns = non_empty_turns(history);
    if turns.is_empty() {
        return Ok(message.to_string());
    }
    let history_text = turns
        .iter()
        .map(|turn| {
            format!(
                "User: {}\nAssistant: {}",
                turn.question.trim(),
                turn.answer.trim()
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let prompt = fill_followup_prompt(&history_text, message);
    let raw = state
        .llm
        .chat(&[ChatMessage::user(prompt)])
        .await?;
    let cleaned = raw
        .trim()
        .trim_matches('"')
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return Ok(message.to_string());
    }
    Ok(cleaned)
}

async fn run_chat_inner(
    state: &AppState,
    job_id: &str,
    request: &ChatRequest,
) -> Result<ChatResponse, AppError> {
    let message = request.message.trim().to_string();
    if message.is_empty() {
        return Err(AppError::BadRequest(
            "pesan tidak boleh kosong".to_string(),
        ));
    }
    if request.collection_id.trim().is_empty() {
        return Err(AppError::BadRequest(
            "koleksi harus dipilih".to_string(),
        ));
    }
    let papers = collections::list_collection_papers(&state.db, &request.collection_id).await?;
    if papers.is_empty() {
        return Err(AppError::BadRequest(
            "koleksi ini belum memiliki paper".to_string(),
        ));
    }
    let llm_options = crate::ai::effective_llm_options(&state.db).await?;
    let current_model = state.embed.resolve_model().await?;
    if !request.rerun
        && request.history.is_empty()
        && let Some(entry) = history::find_reusable(
            &state.db,
            &history::ReuseKey {
                collection_id: Some(&request.collection_id),
                kind: "chat",
                question: &message,
                filters_json: None,
                llm_model: &state.config.llm_model,
                embed_model: &current_model,
                paper_ids: &papers
                    .iter()
                    .filter_map(|paper| paper.id.clone())
                    .collect::<Vec<_>>(),
            },
        )
        .await?
    {
        let sources = history::parse_sources(&entry)?;
        return Ok(ChatResponse {
            question: message.clone(),
            standalone_question: message,
            answer: entry.answer,
            sources,
            ranked: Vec::new(),
            warnings: Vec::new(),
            reused: true,
            embed_model: None,
        });
    }

    progress(state, job_id, "menulis ulang pertanyaan lanjutan").await;
    let standalone = rewrite_followup(state, &request.history, &message).await?;
    progress(state, job_id, "mencari kutipan yang relevan di koleksi").await;

    let (query_vector, embed_model) = state.embed.embed_one_with_model(&standalone).await?;
    let mut paper_ids: Vec<String> = Vec::new();
    let mut papers_by_id: HashMap<String, Paper> = HashMap::new();
    for paper in papers {
        if let Some(id) = paper.id.clone() {
            paper_ids.push(id.clone());
            papers_by_id.insert(id, paper);
        }
    }
    if paper_ids.is_empty() {
        return Err(AppError::BadRequest(
            "koleksi ini belum memiliki paper yang valid".to_string(),
        ));
    }
    let mut warnings = Vec::new();
    let stored_chunks = store::load_fulltext_chunks_for_collection(
        &state.db,
        &request.collection_id,
        &embed_model,
    )
    .await?;
    let other_model = store::count_fulltext_vectors_with_other_model(
        &state.db,
        &request.collection_id,
        &embed_model,
    )
    .await?;
    let (stored_chunks, skipped_dim): (Vec<_>, Vec<_>) = stored_chunks
        .into_iter()
        .partition(|stored| stored.vector.len() == query_vector.len());
    if other_model > 0 || !skipped_dim.is_empty() {
        warnings.push(format!(
            "documents were embedded with another model, re-embed needed \
             ({} vektor model lain, {} vektor dimensi berbeda)",
            other_model,
            skipped_dim.len()
        ));
    }
    if stored_chunks.is_empty() {
        if other_model > 0 || !skipped_dim.is_empty() {
            return Err(AppError::BadRequest(
                "documents were embedded with another model, re-embed needed".to_string(),
            ));
        }
        return Err(AppError::BadRequest(
            "koleksi ini belum memiliki teks yang bisa dicari".to_string(),
        ));
    }
    let records: Vec<VectorRecord> = stored_chunks
        .iter()
        .map(|stored| VectorRecord {
            chunk_id: stored.chunk.id,
            paper_id: stored.chunk.paper_id.clone(),
            vector: stored.vector.clone(),
        })
        .collect();
    let mut vector_store = InMemoryVectorStore::default();
    vector_store.add(records);
    let allowed: HashSet<String> = paper_ids.iter().cloned().collect();
    let hits = vector_store.search(&query_vector, Some(&allowed), llm_options.chat_top_k);
    let ranked = ranked_chunks(&hits, &stored_chunks, &papers_by_id);
    let chunk_by_id: HashMap<i64, &store::StoredChunk> = stored_chunks
        .iter()
        .map(|stored| (stored.chunk.id, stored))
        .collect();
    let mut evidence = Vec::new();
    for hit in hits {
        let Some(stored) = chunk_by_id.get(&hit.chunk_id) else {
            continue;
        };
        let Some(paper) = papers_by_id.get(&stored.chunk.paper_id) else {
            continue;
        };
        evidence.push(answer::EvidenceItem {
            chunk: stored.chunk.clone(),
            paper: paper.clone(),
        });
    }
    let evidence = trim_evidence_to_budget(evidence, llm_options.context_token_budget);
    if evidence.is_empty() {
        return Err(AppError::BadRequest(
            "tidak ada kutipan yang bisa diambil dari koleksi ini".to_string(),
        ));
    }

    progress(state, job_id, "menyusun jawaban").await;
    let answer_length = request
        .answer_length
        .as_deref()
        .map(str::trim)
        .filter(|length| !length.is_empty())
        .unwrap_or(DEFAULT_ANSWER_LENGTH);
    let question_for_llm = match crate::relation::bundle::get_bundle_for_collection(
        &state.db,
        &request.collection_id,
    )
    .await
    {
        Ok(Some(bundle)) => format!(
            "{}\n\nPertanyaan pengguna: {}",
            crate::relation::bundle::format_bundle_context(&bundle),
            standalone
        ),
        _ => standalone.clone(),
    };
    let result =
        answer::answer_question(&state.llm, &question_for_llm, answer_length, evidence).await?;
    warnings.extend(result.warnings);
    Ok(ChatResponse {
        question: message,
        standalone_question: standalone,
        answer: result.answer,
        sources: result.sources,
        ranked,
        warnings,
        reused: false,
        embed_model: Some(embed_model),
    })
}

/// Run the collection chat pipeline for a job. Only papers in the selected
/// collection are ever loaded for retrieval.
pub async fn run_chat_job(state: AppState, job_id: String, request: ChatRequest) {
    let session_id = match sessions::create_session(
        &state.db,
        "chat",
        &request.message,
        Some(&request.collection_id),
        None,
        Some(&state.config.llm_model),
        Some(&state.config.embed_model),
    )
    .await
    {
        Ok(id) => Some(id),
        Err(err) => {
            tracing::warn!(job_id, error = %err, "gagal membuat sesi chat");
            None
        }
    };
    match run_chat_inner(&state, &job_id, &request).await {
        Ok(response) => match serde_json::to_string(&response) {
            Ok(result_json) => {
                if let Some(session_id) = session_id.as_deref() {
                    let paper_ids = match collections::list_collection_papers(
                        &state.db,
                        &request.collection_id,
                    )
                    .await
                    {
                        Ok(papers) => papers
                            .iter()
                            .filter_map(|paper| paper.id.clone())
                            .collect::<Vec<_>>(),
                        Err(err) => {
                            tracing::warn!(
                                job_id,
                                error = %err,
                                "gagal membaca paper koleksi untuk riwayat"
                            );
                            Vec::new()
                        }
                    };
                    let snapshot = match sessions::chat_snapshot_json(
                        &request,
                        &response,
                        Some(&state.config.llm_model),
                    ) {
                        Ok(snapshot) => Some(snapshot),
                        Err(err) => {
                            tracing::warn!(job_id, error = %err, "gagal serialisasi snapshot chat");
                            None
                        }
                    };
                    let sources_json = serde_json::to_string(&response.sources)
                        .unwrap_or_else(|_| "[]".to_string());
                    let embed_model = response
                        .embed_model
                        .as_deref()
                        .or(Some(state.config.embed_model.as_str()));
                    if let Err(err) = sessions::complete_session(
                        &state.db,
                        session_id,
                        "done",
                        &response.answer,
                        &sources_json,
                        &paper_ids,
                        None,
                        Some(&state.config.llm_model),
                        embed_model,
                        snapshot.as_deref(),
                    )
                    .await
                    {
                        tracing::warn!(job_id, error = %err, "gagal menyimpan sesi chat");
                    }
                }
                if let Err(err) =
                    store::finish_job(&state.db, &job_id, "selesai", &result_json).await
                {
                    tracing::error!(job_id, error = %err, "gagal menyimpan hasil job chat");
                }
            }
            Err(err) => {
                if let Some(session_id) = session_id.as_deref()
                    && let Err(session_err) = sessions::fail_session(
                        &state.db,
                        session_id,
                        &format!("gagal serialisasi hasil: {err}"),
                    )
                    .await
                {
                    tracing::warn!(job_id, error = %session_err, "gagal menandai sesi chat gagal");
                }
                if let Err(db_err) = store::fail_job(
                    &state.db,
                    &job_id,
                    "gagal",
                    &format!("gagal serialisasi hasil: {err}"),
                )
                .await
                {
                    tracing::error!(job_id, error = %db_err, "gagal menyimpan error job chat");
                }
            }
        },
        Err(err) => {
            if let Some(session_id) = session_id.as_deref()
                && let Err(session_err) =
                    sessions::fail_session(&state.db, session_id, &err.to_string()).await
            {
                tracing::warn!(job_id, error = %session_err, "gagal menandai sesi chat gagal");
            }
            if let Err(db_err) = store::fail_job(&state.db, &job_id, "gagal", &err.to_string()).await
            {
                tracing::error!(job_id, error = %db_err, "gagal menyimpan error job chat");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::encode_vector;

    #[test]
    fn history_keeps_only_last_three_non_empty_turns() {
        let history = vec![
            ChatTurn {
                question: "q1".to_string(),
                answer: "a1".to_string(),
            },
            ChatTurn {
                question: " ".to_string(),
                answer: "skip".to_string(),
            },
            ChatTurn {
                question: "q2".to_string(),
                answer: "a2".to_string(),
            },
            ChatTurn {
                question: "q3".to_string(),
                answer: "a3".to_string(),
            },
            ChatTurn {
                question: "q4".to_string(),
                answer: "a4".to_string(),
            },
        ];
        let turns = non_empty_turns(&history);
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[0].question, "q2");
        assert_eq!(turns[2].question, "q4");
    }

    #[test]
    fn ranked_chunks_keep_cosine_order_and_numbered_ranks() {
        let paper = Paper {
            id: Some("p".to_string()),
            title: "Dokumen".to_string(),
            ..Paper::default()
        };
        let stored = vec![
            store::StoredChunk {
                chunk: crate::models::Chunk {
                    id: 2,
                    paper_id: "p".to_string(),
                    page: Some(4),
                    chunk_index: 1,
                    text: "kedua".to_string(),
                    is_abstract: false,
                },
                vector: vec![0.0, 1.0],
            },
            store::StoredChunk {
                chunk: crate::models::Chunk {
                    id: 1,
                    paper_id: "p".to_string(),
                    page: Some(2),
                    chunk_index: 0,
                    text: "pertama".to_string(),
                    is_abstract: false,
                },
                vector: vec![1.0, 0.0],
            },
        ];
        let papers: HashMap<String, Paper> =
            [("p".to_string(), paper)].into_iter().collect();
        let hits = vec![
            VectorHit {
                chunk_id: 1,
                paper_id: "p".to_string(),
                score: 0.99,
            },
            VectorHit {
                chunk_id: 2,
                paper_id: "p".to_string(),
                score: 0.5,
            },
        ];
        let ranked = ranked_chunks(&hits, &stored, &papers);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].rank, 1);
        assert_eq!(ranked[0].page, Some(2));
        assert!(ranked[0].score > ranked[1].score);
        assert_eq!(ranked[1].rank, 2);
        assert_eq!(ranked[1].page, Some(4));
    }

    #[tokio::test]
    async fn retrieval_ranks_top_k_and_scopes_to_active_collection() {
        let Some(pool) = crate::db::test_pool().await.ok() else {
            return;
        };
        sqlx::query("INSERT INTO collections (id, name) VALUES ('ca', 'A'), ('cb', 'B')")
            .execute(&pool)
            .await
            .unwrap();
        for (id, title) in [
            ("pa", "Paper A"),
            ("pb", "Paper B"),
            ("pc", "Paper C"),
        ] {
            sqlx::query(
                "INSERT INTO papers (id, title, authors, source) VALUES (?, ?, '[]', 'openalex')",
            )
            .bind(id)
            .bind(title)
            .execute(&pool)
            .await
            .unwrap();
        }
        for (collection, paper) in [("ca", "pa"), ("ca", "pb"), ("cb", "pc")] {
            sqlx::query(
                "INSERT INTO collection_papers (collection_id, paper_id) VALUES (?, ?)",
            )
            .bind(collection)
            .bind(paper)
            .execute(&pool)
            .await
            .unwrap();
        }
        let insert_chunk = |paper_id: &'static str,
                            chunk_index: i64,
                            text: &'static str,
                            is_abstract: bool,
                            vector: Vec<f32>,
                            model: &'static str| {
            let pool = pool.clone();
            async move {
                let result = sqlx::query(
                    "INSERT INTO chunks (paper_id, page, chunk_index, text, is_abstract) \
                     VALUES (?, ?, ?, ?, ?)",
                )
                .bind(paper_id)
                .bind(Some(1i32))
                .bind(chunk_index)
                .bind(text)
                .bind(is_abstract)
                .execute(&pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO embeddings (file_hash, model, chunk_id, vector) \
                     VALUES (?, ?, ?, ?)",
                )
                .bind(format!("{paper_id}-{chunk_index}"))
                .bind(model)
                .bind(result.last_insert_rowid())
                .bind(encode_vector(&vector))
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        insert_chunk("pa", 0, "teks A", false, vec![1.0, 0.0], "m").await;
        insert_chunk("pa", 1, "abstrak A", true, vec![1.0, 0.0], "m").await;
        insert_chunk("pb", 0, "teks B", false, vec![0.8, 0.6], "m").await;
        insert_chunk("pc", 0, "teks C", false, vec![1.0, 0.0], "m").await;
        insert_chunk("pb", 1, "teks B model lama", false, vec![1.0, 0.0], "old").await;

        let stored = store::load_fulltext_chunks_for_collection(&pool, "ca", "m")
            .await
            .unwrap();
        assert_eq!(stored.len(), 2);
        assert!(stored.iter().all(|item| !item.chunk.is_abstract));
        assert!(stored.iter().all(|item| item.chunk.paper_id != "pc"));
        let other = store::count_fulltext_vectors_with_other_model(&pool, "ca", "m")
            .await
            .unwrap();
        assert_eq!(other, 1);

        let mut vector_store = InMemoryVectorStore::default();
        vector_store.add(
            stored
                .iter()
                .map(|item| VectorRecord {
                    chunk_id: item.chunk.id,
                    paper_id: item.chunk.paper_id.clone(),
                    vector: item.vector.clone(),
                })
                .collect(),
        );
        let hits = vector_store.search(
            &[1.0, 0.0],
            None,
            crate::provider_options::DEFAULT_CHAT_TOP_K,
        );
        let papers: HashMap<String, Paper> = [
            (
                "pa".to_string(),
                Paper {
                    id: Some("pa".to_string()),
                    title: "Paper A".to_string(),
                    ..Paper::default()
                },
            ),
            (
                "pb".to_string(),
                Paper {
                    id: Some("pb".to_string()),
                    title: "Paper B".to_string(),
                    ..Paper::default()
                },
            ),
        ]
        .into_iter()
        .collect();
        let ranked = ranked_chunks(&hits, &stored, &papers);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].paper_id, "pa");
        assert_eq!(ranked[0].rank, 1);
        assert_eq!(ranked[1].paper_id, "pb");
        assert_eq!(ranked[1].rank, 2);
        assert!(ranked[0].score >= ranked[1].score);
        assert!(ranked.iter().all(|item| item.paper_id != "pc"));
        pool.close().await;
    }

    fn evidence_item(id: i64, text: &str) -> answer::EvidenceItem {
        answer::EvidenceItem {
            chunk: crate::models::Chunk {
                id,
                paper_id: "p".to_string(),
                page: Some(1),
                chunk_index: id,
                text: text.to_string(),
                is_abstract: false,
            },
            paper: Paper {
                id: Some("p".to_string()),
                title: "Paper".to_string(),
                ..Paper::default()
            },
        }
    }

    #[test]
    fn context_budget_trims_chunks_and_drops_the_tail() {
        let evidence = vec![
            evidence_item(0, &"a".repeat(40)),
            evidence_item(1, &"b".repeat(40)),
            evidence_item(2, &"c".repeat(40)),
        ];
        // 40 chars ~= 10 tokens; budget 15 keeps item 0 and truncates item 1.
        let kept = trim_evidence_to_budget(evidence, 15);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].chunk.text.chars().count(), 40);
        assert_eq!(kept[1].chunk.text.chars().count(), 20);
    }

    #[test]
    fn context_budget_large_enough_keeps_everything() {
        let evidence = vec![
            evidence_item(0, "satu"),
            evidence_item(1, "dua"),
        ];
        let kept = trim_evidence_to_budget(evidence, 1000);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[1].chunk.text, "dua");
    }
}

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
use crate::store;
use crate::vector::{InMemoryVectorStore, VectorRecord, VectorStore};

const MAX_RETRIEVED_CHUNKS: usize = 12;
const MAX_HISTORY_TURNS: usize = 3;
const DEFAULT_ANSWER_LENGTH: &str = "ringkas dan padat";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatTurn {
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub warnings: Vec<String>,
    #[serde(default)]
    pub reused: bool,
    /// Model used for the query embedding; not part of the wire payload.
    #[serde(skip)]
    pub embed_model: Option<String>,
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
    let stored_chunks =
        store::load_chunks_with_vectors(&state.db, &paper_ids, &embed_model).await?;
    let other_model = store::count_vectors_with_other_model(
        &state.db,
        &paper_ids,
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
    let hits = vector_store.search(&query_vector, Some(&allowed), MAX_RETRIEVED_CHUNKS);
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
    let result = answer::answer_question(&state.llm, &standalone, answer_length, evidence).await?;
    warnings.extend(result.warnings);
    Ok(ChatResponse {
        question: message,
        standalone_question: standalone,
        answer: result.answer,
        sources: result.sources,
        warnings,
        reused: false,
        embed_model: Some(embed_model),
    })
}

/// Run the collection chat pipeline for a job. Only papers in the selected
/// collection are ever loaded for retrieval.
pub async fn run_chat_job(state: AppState, job_id: String, request: ChatRequest) {
    match run_chat_inner(&state, &job_id, &request).await {
        Ok(response) => match serde_json::to_string(&response) {
            Ok(result_json) => {
                if !response.reused {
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
                    if let Err(err) = history::save_history(
                        &state.db,
                        history::NewHistory {
                            kind: "chat".to_string(),
                            collection_id: Some(request.collection_id.clone()),
                            question: response.question.clone(),
                            answer: response.answer.clone(),
                            sources: response.sources.clone(),
                            filters_json: None,
                            llm_model: Some(state.config.llm_model.clone()),
                            embed_model: Some(
                                response
                                    .embed_model
                                    .clone()
                                    .unwrap_or_else(|| state.config.embed_model.clone()),
                            ),
                            paper_ids,
                        },
                    )
                    .await
                    {
                        tracing::warn!(job_id, error = %err, "gagal menyimpan riwayat chat");
                    }
                }
                if let Err(err) =
                    store::finish_job(&state.db, &job_id, "selesai", &result_json).await
                {
                    tracing::error!(job_id, error = %err, "gagal menyimpan hasil job chat");
                }
            }
            Err(err) => {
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
}

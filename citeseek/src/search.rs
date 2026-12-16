// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::answer::{self, AnswerResult, EvidenceItem, SourceGroup};
use crate::embeddings::EmbeddingClient;
use crate::errors::AppError;
use crate::history;
use crate::ingestion;
use crate::models::{Filters, JobStatus, Paper, Source};
use crate::papers;
use crate::store;
use crate::vector::{InMemoryVectorStore, VectorRecord, VectorStore};
use crate::AppState;

const PREFILTER_LIMIT: usize = 40;
const MAX_SELECTED_PAPERS: usize = 10;
const MAX_RETRIEVED_CHUNKS: usize = 12;
const DEFAULT_ANSWER_LENGTH: &str = "ringkas dan padat";
const SEARCH_SOURCES: &[Source] = &[
    Source::OpenAlex,
    Source::Crossref,
    Source::SemanticScholar,
    Source::Arxiv,
    Source::PubMed,
    Source::EuropePmc,
    Source::Doaj,
];

fn source_label(source: Source) -> &'static str {
    match source {
        Source::OpenAlex => "OpenAlex",
        Source::Crossref => "Crossref",
        Source::SemanticScholar => "Semantic Scholar",
        Source::Arxiv => "arXiv",
        Source::PubMed => "PubMed",
        Source::EuropePmc => "Europe PMC",
        Source::Doaj => "DOAJ",
        Source::Upload => "Unggahan",
    }
}

/// Dispatch to a source client with `match`, never an async trait object.
async fn search_source(
    state: &AppState,
    source: Source,
    query: &str,
) -> Result<Vec<Paper>, AppError> {
    match source {
        Source::OpenAlex => state.openalex.search(query, 10).await,
        Source::Crossref => state.crossref.search(query, 10).await,
        Source::SemanticScholar => state.semantic_scholar.search(query, 10).await,
        Source::Arxiv => state.arxiv.search(query, 10).await,
        Source::PubMed => state.pubmed.search(query, 10).await,
        Source::EuropePmc => state.europe_pmc.search(query, 10).await,
        Source::Doaj => state.doaj.search(query, 10).await,
        Source::Upload => Ok(Vec::new()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchRequest {
    pub question: String,
    #[serde(default)]
    pub filters: Filters,
    #[serde(default)]
    pub answer_length: Option<String>,
    #[serde(default)]
    pub rerun: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub question: String,
    pub answer: String,
    pub papers: Vec<Paper>,
    pub sources: Vec<SourceGroup>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub reused: bool,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub fn ensure_paper_id(paper: &mut Paper) {
    let has_id = paper
        .id
        .as_deref()
        .map(str::trim)
        .is_some_and(|id| !id.is_empty());
    if has_id {
        return;
    }
    let mut basis = String::new();
    if let Some(doi) = &paper.doi {
        basis.push_str(doi);
    }
    basis.push('|');
    basis.push_str(&paper.title);
    basis.push('|');
    if let Some(year) = paper.year {
        basis.push_str(&year.to_string());
    }
    basis.push('|');
    if let Some(url) = &paper.url {
        basis.push_str(url);
    }
    let hash = ingestion::sha256_hex(basis.as_bytes());
    paper.id = Some(format!("local-{}", &hash[..32]));
}

async fn progress(state: &AppState, job_id: &str, message: &str) {
    if let Err(err) = store::update_job(&state.db, job_id, JobStatus::Running, message).await {
        tracing::warn!(job_id, error = %err, "gagal memperbarui progres job");
    }
}

async fn prefilter_by_embedding(
    embed: &EmbeddingClient,
    query_vector: &[f32],
    candidates: Vec<Paper>,
    limit: usize,
) -> Result<Vec<Paper>, AppError> {
    if candidates.len() <= limit {
        return Ok(candidates);
    }
    let texts: Vec<String> = candidates
        .iter()
        .map(|paper| {
            let mut text = paper.title.clone();
            if let Some(abstract_text) = &paper.abstract_text {
                text.push('\n');
                text.push_str(abstract_text);
            }
            truncate_chars(&text, 4000)
        })
        .collect();
    let vectors = embed.embed(&texts).await?;
    if vectors.len() != candidates.len() {
        return Err(AppError::InvalidResponse(format!(
            "jumlah vektor prefilter {} tidak cocok dengan kandidat {}",
            vectors.len(),
            candidates.len()
        )));
    }
    let records: Vec<VectorRecord> = vectors
        .into_iter()
        .enumerate()
        .map(|(index, vector)| VectorRecord {
            chunk_id: index as i64,
            paper_id: candidates[index]
                .id
                .clone()
                .unwrap_or_else(|| index.to_string()),
            vector,
        })
        .collect();
    let mut store = InMemoryVectorStore::default();
    store.add(records);
    let hits = store.search(query_vector, None, limit);
    let mut selected = Vec::new();
    for hit in hits {
        if let Some(paper) = candidates.get(hit.chunk_id as usize) {
            selected.push(paper.clone());
        }
    }
    Ok(selected)
}

async fn run_search_inner(
    state: &AppState,
    job_id: &str,
    request: &SearchRequest,
) -> Result<SearchResponse, AppError> {
    let question = request.question.trim().to_string();
    if question.is_empty() {
        return Err(AppError::BadRequest(
            "pertanyaan tidak boleh kosong".to_string(),
        ));
    }
    let mut warnings: Vec<String> = Vec::new();

    progress(state, job_id, "memperluas pertanyaan menjadi beberapa query").await;
    let queries = state.llm.expand_queries(&question, 4).await?;

    let mut papers_found: Vec<Paper> = Vec::new();
    let mut attempts = 0usize;
    let mut failures = 0usize;
    let total_sources = SEARCH_SOURCES.len();
    for (query_index, query) in queries.iter().enumerate() {
        for (source_index, source) in SEARCH_SOURCES.iter().enumerate() {
            attempts += 1;
            let message = format!(
                "mencari paper di {} ({}/{}, query {}/{})",
                source_label(*source),
                source_index + 1,
                total_sources,
                query_index + 1,
                queries.len()
            );
            progress(state, job_id, &message).await;
            match search_source(state, *source, query).await {
                Ok(mut found) => papers_found.append(&mut found),
                Err(err) => {
                    failures += 1;
                    warnings.push(format!(
                        "{} gagal untuk query \"{}\": {err}",
                        source_label(*source),
                        truncate_chars(query, 60)
                    ));
                }
            }
        }
    }
    if failures == attempts && papers_found.is_empty() {
        return Err(AppError::External(format!(
            "semua sumber gagal: {}",
            warnings.join("; ")
        )));
    }

    let mut candidates = papers::dedupe_papers(papers_found);
    for paper in &mut candidates {
        ensure_paper_id(paper);
    }
    papers::apply_filters(&mut candidates, &request.filters);
    if candidates.is_empty() {
        return Err(AppError::NotFound(
            "tidak ada paper yang cocok dengan pertanyaan dan filter".to_string(),
        ));
    }

    let mut query_vector: Option<Vec<f32>> = None;
    if candidates.len() > PREFILTER_LIMIT {
        progress(
            state,
            job_id,
            &format!(
                "menyaring {} kandidat berdasarkan kemiripan embedding",
                candidates.len()
            ),
        )
        .await;
        let vector = state.embed.embed_one(&question).await?;
        candidates = prefilter_by_embedding(
            &state.embed,
            &vector,
            candidates,
            PREFILTER_LIMIT,
        )
        .await?;
        query_vector = Some(vector);
    }

    progress(state, job_id, "memilih paper yang paling relevan").await;
    let selected = state
        .llm
        .rerank_papers(&question, &candidates, MAX_SELECTED_PAPERS)
        .await?;
    if selected.is_empty() {
        return Err(AppError::NotFound(
            "model tidak memilih paper yang relevan".to_string(),
        ));
    }

    let total_selected = selected.len();
    progress(
        state,
        job_id,
        &format!("membaca 0 dari {total_selected} paper"),
    )
    .await;
    let mut ingested_papers: Vec<Paper> = Vec::new();
    for (index, mut paper) in selected.into_iter().enumerate() {
        ensure_paper_id(&mut paper);
        let paper_id = paper
            .id
            .clone()
            .ok_or_else(|| AppError::Internal("paper tanpa id setelah normalisasi".to_string()))?;
        let stored = store::get_paper(&state.db, &paper_id).await.ok().flatten();
        let has_pdf = paper
            .pdf_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty());
        let mut final_paper: Option<Paper> = None;
        if let Some(stored_paper) = &stored {
            let already = store::paper_ingested(&state.db, &paper_id, state.embed.model()).await?;
            if already && (!stored_paper.abstract_only || !has_pdf) {
                final_paper = Some(stored_paper.clone());
            }
        }

        if final_paper.is_none() {
            let mut pdf_failed = false;
            if let Some(url) = paper
                .pdf_url
                .clone()
                .filter(|url| !url.trim().is_empty())
            {
                match ingestion::ingest_pdf_url(
                    &state.http,
                    Path::new(&state.config.data_dir),
                    &state.db,
                    &state.embed,
                    &state.converter,
                    &mut paper,
                    &url,
                )
                .await
                {
                    Ok(result) => {
                        tracing::debug!(
                            file_hash = %result.file_hash,
                            chunk_count = result.chunk_count,
                            used_abstract = result.used_abstract,
                            "paper berhasil dibaca"
                        );
                        final_paper = Some(paper.clone());
                    }
                    Err(err) => {
                        pdf_failed = true;
                        warnings.push(format!(
                            "gagal membaca PDF \"{}\": {err}",
                            truncate_chars(&paper.title, 80)
                        ));
                    }
                }
            }
            if final_paper.is_none()
                && paper
                    .abstract_text
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty())
            {
                match ingestion::ingest_abstract(&state.db, &state.embed, &mut paper).await {
                    Ok(_) => {
                        if pdf_failed {
                            warnings.push(format!(
                                "memakai abstrak untuk \"{}\"",
                                truncate_chars(&paper.title, 80)
                            ));
                        }
                        final_paper = Some(paper.clone());
                    }
                    Err(err) => warnings.push(format!(
                        "gagal memakai abstrak \"{}\": {err}",
                        truncate_chars(&paper.title, 80)
                    )),
                }
            }
            if final_paper.is_none() {
                warnings.push(format!(
                    "paper dilewati karena tidak ada teks yang bisa dibaca: \"{}\"",
                    truncate_chars(&paper.title, 80)
                ));
            }
        }
        if let Some(final_paper) = final_paper {
            ingested_papers.push(final_paper);
        }
        progress(
            state,
            job_id,
            &format!("membaca {} dari {total_selected} paper", index + 1),
        )
        .await;
    }
    if ingested_papers.is_empty() {
        return Err(AppError::BadRequest(format!(
            "tidak ada paper yang berhasil dibaca{}",
            if warnings.is_empty() {
                String::new()
            } else {
                format!(": {}", warnings.join("; "))
            }
        )));
    }

    progress(state, job_id, "mencari kutipan yang relevan").await;
    let mut final_papers: Vec<Paper> = Vec::new();
    let mut papers_by_id: HashMap<String, Paper> = HashMap::new();
    for paper in &ingested_papers {
        let Some(id) = paper.id.clone() else { continue };
        let resolved = store::get_paper(&state.db, &id)
            .await?
            .unwrap_or_else(|| paper.clone());
        papers_by_id.insert(id.clone(), resolved.clone());
        final_papers.push(resolved);
    }
    let paper_ids: Vec<String> = final_papers
        .iter()
        .filter_map(|paper| paper.id.clone())
        .collect();
    let filters_json = serde_json::to_string(&request.filters)
        .unwrap_or_else(|_| "{}".to_string());
    if !request.rerun
        && let Some(entry) = history::find_reusable(
            &state.db,
            &history::ReuseKey {
                collection_id: None,
                kind: "search",
                question: &question,
                filters_json: Some(&filters_json),
                llm_model: &state.config.llm_model,
                embed_model: &state.config.embed_model,
                paper_ids: &paper_ids,
            },
        )
        .await?
    {
        let sources = history::parse_sources(&entry)?;
        return Ok(SearchResponse {
            question,
            answer: entry.answer,
            papers: final_papers,
            sources,
            warnings,
            reused: true,
        });
    }
    let query_vector = match query_vector {
        Some(vector) => vector,
        None => state.embed.embed_one(&question).await?,
    };
    let stored_chunks =
        store::load_chunks_with_vectors(&state.db, &paper_ids, state.embed.model()).await?;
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
    let mut evidence: Vec<EvidenceItem> = Vec::new();
    for hit in hits {
        let Some(stored) = chunk_by_id.get(&hit.chunk_id) else {
            continue;
        };
        let Some(paper) = papers_by_id.get(&stored.chunk.paper_id) else {
            continue;
        };
        evidence.push(EvidenceItem {
            chunk: stored.chunk.clone(),
            paper: paper.clone(),
        });
    }

    progress(state, job_id, "menyusun jawaban").await;
    let answer_length = request
        .answer_length
        .as_deref()
        .map(str::trim)
        .filter(|length| !length.is_empty())
        .unwrap_or(DEFAULT_ANSWER_LENGTH);
    let answer_result: AnswerResult =
        answer::answer_question(&state.llm, &question, answer_length, evidence).await?;
    warnings.extend(answer_result.warnings);

    Ok(SearchResponse {
        question,
        answer: answer_result.answer,
        papers: final_papers,
        sources: answer_result.sources,
        warnings,
        reused: false,
    })
}

/// Run the search-and-answer pipeline for a job, recording progress and result
/// in MySQL. Errors are stored on the job instead of escaping the task.
pub async fn run_search_job(state: AppState, job_id: String, request: SearchRequest) {
    match run_search_inner(&state, &job_id, &request).await {
        Ok(response) => match serde_json::to_string(&response) {
            Ok(result_json) => {
                if !response.reused {
                    let filters_json = serde_json::to_string(&request.filters)
                        .unwrap_or_else(|_| "{}".to_string());
                    let paper_ids: Vec<String> = response
                        .papers
                        .iter()
                        .filter_map(|paper| paper.id.clone())
                        .collect();
                    if let Err(err) = history::save_history(
                        &state.db,
                        history::NewHistory {
                            kind: "search".to_string(),
                            collection_id: None,
                            question: response.question.clone(),
                            answer: response.answer.clone(),
                            sources: response.sources.clone(),
                            filters_json: Some(filters_json),
                            llm_model: Some(state.config.llm_model.clone()),
                            embed_model: Some(state.config.embed_model.clone()),
                            paper_ids,
                        },
                    )
                    .await
                    {
                        tracing::warn!(job_id, error = %err, "gagal menyimpan riwayat pencarian");
                    }
                }
                if let Err(err) =
                    store::finish_job(&state.db, &job_id, "selesai", &result_json).await
                {
                    tracing::error!(job_id, error = %err, "gagal menyimpan hasil job");
                }
            }
            Err(err) => {
                if let Err(db_err) =
                    store::fail_job(&state.db, &job_id, "gagal", &format!("gagal serialisasi hasil: {err}")).await
                {
                    tracing::error!(job_id, error = %db_err, "gagal menyimpan error job");
                }
            }
        },
        Err(err) => {
            if let Err(db_err) =
                store::fail_job(&state.db, &job_id, "gagal", &err.to_string()).await
            {
                tracing::error!(job_id, error = %db_err, "gagal menyimpan error job");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
    use std::str::FromStr;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use crate::config::Config;
    use crate::ingestion::{PageChunk, PdfConverter};

    struct LlmResponder;

    impl Respond for LlmResponder {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let combined = body["messages"]
                .as_array()
                .map(|messages| {
                    messages
                        .iter()
                        .filter_map(|message| message["content"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            let content = if combined.contains("diverse search queries") {
                r#"["kafein memori kerja"]"#.to_string()
            } else if combined.contains("screening literature") {
                r#"{"selected":[{"key":"P1","relevance":9,"reason":"relevan"}]}"#.to_string()
            } else if combined.contains("extract evidence") {
                r#"{"summary":"Kafein meningkatkan memori kerja.","relevance_score":9}"#.to_string()
            } else if combined.contains("Answer the question using ONLY") {
                "Kafein meningkatkan memori kerja [S1].".to_string()
            } else {
                "{}".to_string()
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{"message": {"content": content}}]
            }))
        }
    }

    struct EmbedResponder;

    impl Respond for EmbedResponder {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let count = body["input"].as_array().map(|input| input.len()).unwrap_or(0);
            let data: Vec<Value> = (0..count)
                .map(|index| json!({"index": index, "embedding": [1.0, 0.0, 0.0]}))
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({"data": data}))
        }
    }

    fn test_database_url() -> Option<String> {
        let read = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        if let Some(url) = read("DATABASE_URL") {
            return Some(url);
        }
        dotenvy::dotenv().ok();
        read("DATABASE_URL")
    }

    async fn test_pool() -> Option<sqlx::MySqlPool> {
        let url = test_database_url()?;
        let options = MySqlConnectOptions::from_str(&url)
            .map(|options| options.database("citeseek_test"))
            .ok()?;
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
    async fn mocked_search_ingests_downloads_and_cites_pages() {
        let Some(pool) = test_pool().await else {
            eprintln!("tes pipeline dilewati: DATABASE_URL belum diisi");
            return;
        };
        let server = MockServer::start().await;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let paper_id = format!("https://openalex.org/W{suffix}");
        let pdf_url = format!("{}/paper.pdf", server.uri());
        let works = json!({
            "results": [{
                "id": paper_id,
                "doi": format!("https://doi.org/10.9999/{suffix}"),
                "title": "Kafein dan memori kerja",
                "publication_year": 2025,
                "authorships": [{"author": {"display_name": "Penulis Uji"}}],
                "primary_location": {"source": {"display_name": "Jurnal Uji"}},
                "best_oa_location": {"pdf_url": pdf_url},
                "abstract_inverted_index": {"Abstrak": [0], "uji": [1]},
                "cited_by_count": 3,
                "type": "article"
            }]
        });
        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(200).set_body_json(works))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/crossref/works"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ok",
                "message": {"total-results": 0, "items": []}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/paper.pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"%PDF-1.7\nmock"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(LlmResponder)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/embeddings"))
            .respond_with(EmbedResponder)
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_string_lossy().to_string();
        let config = Config::from_lookup(|key| match key {
            "LLM_BASE_URL" => Some(format!("{}/v1", server.uri())),
            "LLM_API_KEY" => Some("test-key".to_string()),
            "LLM_MODEL" => Some("test-model".to_string()),
            "EMBED_BASE_URL" => Some(format!("{}/v1", server.uri())),
            "EMBED_API_KEY" => Some("test-key".to_string()),
            "EMBED_MODEL" => Some("test-model".to_string()),
            "CONTACT_EMAIL" => Some("test@example.com".to_string()),
            "OPENALEX_BASE_URL" => Some(server.uri()),
            "CROSSREF_BASE_URL" => Some(format!("{}/crossref", server.uri())),
            "SEMANTIC_SCHOLAR_BASE_URL" => Some(server.uri()),
            "ARXIV_BASE_URL" => Some(server.uri()),
            "PUBMED_BASE_URL" => Some(server.uri()),
            "EUROPE_PMC_BASE_URL" => Some(server.uri()),
            "DOAJ_BASE_URL" => Some(server.uri()),
            "DATA_DIR" => Some(data_dir.clone()),
            _ => None,
        });
        let mut state = AppState::from_config(config, pool.clone()).unwrap();
        state.converter = PdfConverter::mock(vec![PageChunk {
            page: 1,
            markdown: "Kafein meningkatkan memori kerja pada partisipan. ".repeat(30),
        }]);
        let job_id = store::create_job(&pool, "search").await.unwrap();
        let request = SearchRequest {
            question: "Apakah kafein meningkatkan memori kerja?".to_string(),
            filters: Filters::default(),
            answer_length: None,
            rerun: false,
        };
        run_search_job(state, job_id.clone(), request).await;

        let job = store::get_job(&pool, &job_id).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Done, "job: {job:?}");
        assert_eq!(job.message, "selesai");
        let result: SearchResponse =
            serde_json::from_str(job.result_json.as_deref().unwrap()).unwrap();
        assert!(result.answer.contains("[S1, hal. 1]"), "{}", result.answer);
        assert_eq!(result.papers.len(), 1);
        assert_eq!(result.papers[0].id.as_deref(), Some(paper_id.as_str()));
        assert!(!result.papers[0].abstract_only);
        assert_eq!(result.sources.len(), 1);
        assert_eq!(result.sources[0].citations[0].page, Some(1));
        assert_eq!(result.sources[0].citations[0].key, "S1");
        assert!(
            result
                .warnings
                .iter()
                .any(|warning| warning.contains("gagal untuk query")),
            "sumber yang gagal harus menjadi peringatan, bukan kegagalan: {:?}",
            result.warnings
        );
        assert!(
            result.warnings.iter().any(|warning| warning.contains("PubMed")),
            "peringatan sumber lain harus tetap dilaporkan: {:?}",
            result.warnings
        );

        sqlx::query("DELETE FROM jobs WHERE id = ?")
            .bind(&job_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM papers WHERE id = ?")
            .bind(&paper_id)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
}

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use serde::{Deserialize, Serialize};

use crate::answer::SourceGroup;
use crate::embeddings::EmbeddingClient;
use crate::errors::AppError;
use crate::history;
use crate::ingestion;
use crate::models::{Filters, JobStatus, Paper, Source};
use crate::papers;
use crate::store;
use crate::vector::{InMemoryVectorStore, VectorRecord, VectorStore};
use crate::AppState;

const MAX_RANKED_PAPERS: usize = 25;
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
    /// Search no longer performs automatic LLM analysis; this stays empty so
    /// older clients/history payloads keep their shape.
    #[serde(default)]
    pub answer: String,
    pub papers: Vec<Paper>,
    #[serde(default)]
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

fn paper_embedding_text(paper: &Paper) -> String {
    let mut text = paper.title.clone();
    if let Some(abstract_text) = &paper.abstract_text {
        text.push('\n');
        text.push_str(abstract_text);
    }
    truncate_chars(&text, 4000)
}

/// Rank candidate papers by cosine similarity between the question embedding
/// and each paper's title+abstract embedding. This replaces the old LLM
/// screening step and keeps ranking lightweight.
async fn rank_by_embedding(
    embed: &EmbeddingClient,
    query: &str,
    candidates: Vec<Paper>,
) -> Result<Vec<Paper>, AppError> {
    if candidates.is_empty() {
        return Ok(candidates);
    }
    let query_vector = embed.embed_one(query).await?;
    let texts: Vec<String> = candidates.iter().map(paper_embedding_text).collect();
    let vectors = embed.embed(&texts).await?;
    if vectors.len() != candidates.len() {
        return Err(AppError::InvalidResponse(format!(
            "jumlah vektor ranking {} tidak cocok dengan kandidat {}",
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
    let hits = store.search(&query_vector, None, candidates.len());
    Ok(hits
        .into_iter()
        .filter_map(|hit| candidates.get(hit.chunk_id as usize).cloned())
        .collect())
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

    progress(
        state,
        job_id,
        &format!(
            "menghitung skor kemiripan dan mengurutkan {} paper",
            candidates.len()
        ),
    )
    .await;
    let mut ranked = rank_by_embedding(&state.embed, &question, candidates).await?;
    ranked.truncate(MAX_RANKED_PAPERS);

    Ok(SearchResponse {
        question,
        answer: String::new(),
        papers: ranked,
        sources: Vec::new(),
        warnings,
        reused: false,
    })
}

/// Run the search pipeline for a job, recording progress and result in
/// SQLite. Errors are stored on the job instead of escaping the task.
pub async fn run_search_job(state: AppState, job_id: String, request: SearchRequest) {
    match run_search_inner(&state, &job_id, &request).await {
        Ok(response) => match serde_json::to_string(&response) {
            Ok(result_json) => {
                let filters_json =
                    serde_json::to_string(&request.filters).unwrap_or_else(|_| "{}".to_string());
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
                if let Err(err) =
                    store::finish_job(&state.db, &job_id, "selesai", &result_json).await
                {
                    tracing::error!(job_id, error = %err, "gagal menyimpan hasil job");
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
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use crate::config::Config;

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

    async fn test_pool() -> Option<sqlx::SqlitePool> {
        crate::db::test_pool().await.ok()
    }

    #[tokio::test]
    async fn mocked_search_returns_ranked_papers_without_llm_answer() {
        let Some(pool) = test_pool().await else {
            eprintln!("tes pipeline dilewati: gagal membuat database SQLite");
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
        let state = AppState::from_config(config, pool.clone()).unwrap();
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
        assert!(result.answer.is_empty(), "pencarian tidak boleh menganalisis LLM");
        assert!(result.sources.is_empty());
        assert_eq!(result.papers.len(), 1);
        assert_eq!(result.papers[0].id.as_deref(), Some(paper_id.as_str()));
        assert_eq!(
            result.papers[0].pdf_url.as_deref(),
            Some(pdf_url.as_str())
        );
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
        let chunk_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks WHERE paper_id = ?")
            .bind(&paper_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(chunk_count, 0, "pencarian tidak boleh mengunduh/embed PDF");

        sqlx::query("DELETE FROM jobs WHERE id = ?")
            .bind(&job_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM history WHERE question = ?")
            .bind("Apakah kafein meningkatkan memori kerja?")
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

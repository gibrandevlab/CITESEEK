// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use futures::stream::{self, StreamExt};

use crate::AppState;
use crate::answer::SourceGroup;
use crate::embeddings::EmbeddingClient;
use crate::errors::AppError;
use crate::ingestion;
use crate::llm::QueryExpansion;
use crate::models::{Filters, JobStatus, Paper, Source};
use crate::papers;
use crate::query_lang::{self, QueryLang};
use crate::sessions;
use crate::store;
use crate::vector::{InMemoryVectorStore, VectorRecord, VectorStore};

const MAX_RANKED_PAPERS: usize = 25;
const MAX_CONCURRENT_SOURCE_CALLS: usize = 4;
/// arXiv and Semantic Scholar are the most rate-limited sources; only the
/// original question plus one best variant are sent to each.
const MAX_VARIANTS_RATE_LIMITED_SOURCES: usize = 2;
const SEARCH_SOURCES: &[Source] = &[
    Source::OpenAlex,
    Source::Crossref,
    Source::SemanticScholar,
    Source::Arxiv,
    Source::PubMed,
    Source::EuropePmc,
    Source::Doaj,
    Source::JurnalBsi,
];

fn source_supports_category(source: Source, category: Option<&str>) -> bool {
    let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    match cat.to_ascii_lowercase().as_str() {
        "article" => matches!(
            source,
            Source::OpenAlex
                | Source::Crossref
                | Source::SemanticScholar
                | Source::PubMed
                | Source::EuropePmc
                | Source::Doaj
                | Source::JurnalBsi
        ),
        "preprint" => matches!(
            source,
            Source::OpenAlex
                | Source::Crossref
                | Source::SemanticScholar
                | Source::Arxiv
                | Source::PubMed
                | Source::EuropePmc
        ),
        "book" | "book-chapter" => matches!(
            source,
            Source::OpenAlex
                | Source::Crossref
                | Source::SemanticScholar
                | Source::PubMed
                | Source::EuropePmc
        ),
        "proceedings-article" | "dissertation" => matches!(
            source,
            Source::OpenAlex | Source::Crossref | Source::SemanticScholar | Source::EuropePmc
        ),
        "report" | "dataset" => matches!(
            source,
            Source::OpenAlex | Source::Crossref | Source::EuropePmc
        ),
        _ => true,
    }
}

fn source_label(source: Source) -> &'static str {
    match source {
        Source::OpenAlex => "OpenAlex",
        Source::Crossref => "Crossref",
        Source::SemanticScholar => "Semantic Scholar",
        Source::Arxiv => "arXiv",
        Source::PubMed => "PubMed",
        Source::EuropePmc => "Europe PMC",
        Source::Doaj => "DOAJ",
        Source::JurnalBsi => "UBSI e-Journal",
        Source::Upload => "Unggahan",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceDescriptor {
    pub id: String,
    pub label: String,
}

/// Progressive search events, serialized as `{"event": "<name>", ...}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SearchEvent {
    Started {
        session_id: String,
        question: String,
        sources: Vec<SourceDescriptor>,
    },
    SourceDone {
        source: String,
        label: String,
        papers: Vec<Paper>,
        #[serde(default)]
        warning: Option<String>,
        /// ok | limited | failed (for the per-source status indicator).
        #[serde(default)]
        status: Option<String>,
        /// Number of papers returned by this source before de-duplication.
        #[serde(default)]
        count: Option<usize>,
    },
    SourceFailed {
        source: String,
        label: String,
        warning: String,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        count: Option<usize>,
    },
    Notice {
        source: String,
        kind: String,
        severity: String,
        message: String,
    },
    Scoring {
        candidates: usize,
    },
    Final {
        session_id: String,
        response: SearchResponse,
    },
    Error {
        session_id: String,
        message: String,
    },
}

impl SearchEvent {
    pub fn event_name(&self) -> &'static str {
        match self {
            SearchEvent::Started { .. } => "started",
            SearchEvent::SourceDone { .. } => "source_done",
            SearchEvent::SourceFailed { .. } => "source_failed",
            SearchEvent::Notice { .. } => "notice",
            SearchEvent::Scoring { .. } => "scoring",
            SearchEvent::Final { .. } => "final",
            SearchEvent::Error { .. } => "error",
        }
    }
}

async fn emit(events: Option<&mpsc::Sender<SearchEvent>>, event: SearchEvent) {
    if let Some(sender) = events
        && sender.send(event).await.is_err()
    {
        // Receiver disconnected (client closed the stream); the pipeline keeps
        // running so the session still gets persisted.
        tracing::debug!("penerima event pencarian sudah ditutup");
    }
}

/// Dispatch to a source client with `match`, never an async trait object.
pub(crate) async fn search_source_with_limit(
    state: &AppState,
    source: Source,
    query: &str,
    category: Option<&str>,
    limit: usize,
) -> Result<Vec<Paper>, AppError> {
    let limit = limit.max(1);
    match source {
        Source::OpenAlex => state.openalex.search_with_category(query, limit, category).await,
        Source::Crossref => state.crossref.search_with_category(query, limit, category).await,
        Source::SemanticScholar => {
            state
                .semantic_scholar
                .search_with_category(query, limit, category)
                .await
        }
        Source::Arxiv => state.arxiv.search(query, limit).await,
        Source::PubMed => state.pubmed.search_with_category(query, limit, category).await,
        Source::EuropePmc => state.europe_pmc.search_with_category(query, limit, category).await,
        Source::Doaj => state.doaj.search(query, limit).await,
        Source::JurnalBsi => {
            crate::oai_pmh::search_local_records(
                &state.db,
                crate::oai_pmh::JURNAL_BSI_OAI_URL,
                query,
                Source::JurnalBsi,
                limit as i64,
            )
            .await
        }
        Source::Upload => Ok(Vec::new()),
    }
}

async fn search_source(
    state: &AppState,
    source: Source,
    query: &str,
    category: Option<&str>,
) -> Result<Vec<Paper>, AppError> {
    let default_limit = match source {
        Source::JurnalBsi => 15,
        _ => 10,
    };
    search_source_with_limit(state, source, query, category, default_limit).await
}

/// Wrap a source call with the local SQLite cache (24h TTL for queries) so
/// repeated searches do not spend provider quota.
pub(crate) async fn search_source_cached_with_limit(
    state: &AppState,
    source: Source,
    query: &str,
    category: Option<&str>,
    limit: usize,
    use_cache: bool,
) -> Result<Vec<Paper>, AppError> {
    if crate::source_http::is_cancelled() {
        return Err(AppError::Source(Box::new(
            crate::source_error::SourceError::new(
                source,
                crate::source_error::ErrorKind::Cancelled,
                "pencarian dibatalkan",
            ),
        )));
    }
    let key = format!("{}|limit={}", query_dedup_key(query), limit.max(1));
    if use_cache
        && let Ok(Some(json)) = sqlx::query_scalar::<_, String>(
            "SELECT papers_json FROM source_cache \
             WHERE source = ? AND query_key = ? AND expires_at > strftime('%s','now')",
        )
        .bind(source.as_str())
        .bind(&key)
        .fetch_optional(&state.db)
        .await
        && let Ok(papers) = serde_json::from_str::<Vec<Paper>>(&json)
    {
        return Ok(papers);
    }
    let papers = search_source_with_limit(state, source, query, category, limit).await?;
    if use_cache {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_secs() as i64)
            .unwrap_or(0);
        let expires = now + 24 * 60 * 60;
        if let Ok(json) = serde_json::to_string(&papers) {
            let _ = sqlx::query(
                "INSERT INTO source_cache (source, query_key, papers_json, created_at, expires_at) \
                 VALUES (?, ?, ?, ?, ?) \
                 ON CONFLICT(source, query_key) DO UPDATE SET \
                 papers_json = excluded.papers_json, created_at = excluded.created_at, \
                 expires_at = excluded.expires_at",
            )
            .bind(source.as_str())
            .bind(&key)
            .bind(json)
            .bind(now)
            .bind(expires)
            .execute(&state.db)
            .await;
        }
    }
    Ok(papers)
}

async fn search_source_cached(
    state: &AppState,
    source: Source,
    query: &str,
    category: Option<&str>,
    use_cache: bool,
) -> Result<Vec<Paper>, AppError> {
    if crate::source_http::is_cancelled() {
        return Err(AppError::Source(Box::new(
            crate::source_error::SourceError::new(
                source,
                crate::source_error::ErrorKind::Cancelled,
                "pencarian dibatalkan",
            ),
        )));
    }
    let key = query_dedup_key(query);
    if use_cache
        && let Ok(Some(json)) = sqlx::query_scalar::<_, String>(
            "SELECT papers_json FROM source_cache \
             WHERE source = ? AND query_key = ? AND expires_at > strftime('%s','now')",
        )
        .bind(source.as_str())
        .bind(&key)
        .fetch_optional(&state.db)
        .await
        && let Ok(papers) = serde_json::from_str::<Vec<Paper>>(&json)
    {
        return Ok(papers);
    }
    let papers = search_source(state, source, query, category).await?;
    if use_cache {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_secs() as i64)
            .unwrap_or(0);
        let expires = now + 24 * 60 * 60;
        if let Ok(json) = serde_json::to_string(&papers) {
            let _ = sqlx::query(
                "INSERT INTO source_cache (source, query_key, papers_json, created_at, expires_at) \
                 VALUES (?, ?, ?, ?, ?) \
                 ON CONFLICT(source, query_key) DO UPDATE SET \
                 papers_json = excluded.papers_json, created_at = excluded.created_at, \
                 expires_at = excluded.expires_at",
            )
            .bind(source.as_str())
            .bind(&key)
            .bind(json)
            .bind(now)
            .bind(expires)
            .execute(&state.db)
            .await;
        }
    }
    Ok(papers)
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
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
    /// Model used by the re-rank embedding; not part of the wire payload.
    #[serde(skip)]
    pub embed_model: Option<String>,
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

async fn progress(state: &AppState, job_id: Option<&str>, message: &str) {
    let Some(job_id) = job_id else {
        return;
    };
    if let Err(err) = store::update_job(&state.db, job_id, JobStatus::Running, message).await {
        tracing::warn!(job_id, error = %err, "gagal memperbarui progres job");
    }
}

/// Build one task per (source, query variant). English-oriented sources get
/// the English variant; DOAJ (multilingual) gets both. Missing translations
/// fall back to the original question and flag `used_fallback`.
pub(crate) fn build_source_tasks(
    expansion: &QueryExpansion,
    detected: QueryLang,
    question: &str,
) -> (Vec<(Source, String)>, bool) {
    let mut tasks: Vec<(Source, String)> = Vec::new();
    let mut used_fallback = false;
    for source in SEARCH_SOURCES {
        let languages: &[QueryLang] = if matches!(source, Source::Doaj) {
            &[QueryLang::English, QueryLang::Indonesian]
        } else {
            &[QueryLang::English]
        };
        for language in languages {
            let variants: &[String] = match language {
                QueryLang::English => &expansion.english,
                QueryLang::Indonesian => &expansion.indonesian,
                QueryLang::Unknown => &[],
            };
            let (mut queries, fallback) = if !variants.is_empty() {
                (variants.to_vec(), false)
            } else if detected == *language && !expansion.queries.is_empty() {
                (expansion.queries.clone(), false)
            } else {
                (vec![question.to_string()], true)
            };
            if fallback {
                used_fallback = true;
            }
            if matches!(*source, Source::Arxiv | Source::SemanticScholar) {
                let mut limited = Vec::new();
                limited.push(question.to_string());
                if let Some(best) = queries.first() {
                    limited.push(best.clone());
                }
                limited.truncate(MAX_VARIANTS_RATE_LIMITED_SOURCES);
                queries = limited;
            }
            for query in queries {
                let key = query_dedup_key(&query);
                if !tasks.iter().any(|(existing_source, existing)| {
                    existing_source == source && query_dedup_key(existing) == key
                }) {
                    tasks.push((*source, query));
                }
            }
        }
    }
    (tasks, used_fallback)
}

/// Normalize a query for duplicate detection: trim, collapse whitespace, and
/// lowercase. The original query text is still what gets sent.
fn query_dedup_key(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// One warning line per failed source; full per-query errors stay in logs.
fn collapse_source_failure(source: Source, errors: &[String]) -> String {
    let rate_limited = errors.iter().any(|error| {
        error.contains("HTTP 429")
            || error.contains("HTTP 409")
            || error.contains("kuota")
            || error.contains("circuit breaker")
            || error.contains("dibatasi")
    });
    let count = errors.len();
    if rate_limited {
        format!(
            "{}: dibatasi (429), {} query dilewati",
            source_label(source),
            count
        )
    } else {
        format!(
            "{}: gagal dihubungi, {} query dilewati",
            source_label(source),
            count
        )
    }
}

/// Status shown next to a source after it finishes: ok, limited, or failed.
fn source_status(errors: &[String]) -> &'static str {
    if errors.is_empty() {
        "ok"
    } else if errors.iter().any(|error| {
        error.contains("HTTP 429")
            || error.contains("HTTP 409")
            || error.contains("kuota")
            || error.contains("dibatasi")
            || error.contains("circuit breaker")
    }) {
        "limited"
    } else {
        "failed"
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
struct RankedCandidates {
    papers: Vec<Paper>,
    warnings: Vec<String>,
    model: Option<String>,
}

async fn rank_by_embedding(
    embed: &EmbeddingClient,
    query: &str,
    candidates: Vec<Paper>,
) -> Result<RankedCandidates, AppError> {
    let mut warnings = Vec::new();
    if candidates.is_empty() {
        return Ok(RankedCandidates {
            papers: candidates,
            warnings,
            model: None,
        });
    }
    let mut query_output = embed.embed_query_with_model(query).await?;
    let model = query_output.model.clone();
    let query_vector = query_output
        .vectors
        .pop()
        .ok_or_else(|| AppError::InvalidResponse("embedding query kosong".to_string()))?;
    let texts: Vec<String> = candidates.iter().map(paper_embedding_text).collect();
    let candidate_output = embed.embed_passages_with_model(&texts).await?;
    if candidate_output.model != model {
        warnings.push(format!(
            "documents were embedded with another model, re-embed needed \
             (query: {model}, dokumen: {})",
            candidate_output.model
        ));
        return Ok(RankedCandidates {
            papers: candidates,
            warnings,
            model: Some(model),
        });
    }
    if candidate_output.vectors.len() != candidates.len() {
        return Err(AppError::InvalidResponse(format!(
            "jumlah vektor ranking {} tidak cocok dengan kandidat {}",
            candidate_output.vectors.len(),
            candidates.len()
        )));
    }
    let query_dim = query_vector.len();
    let mut matched: Vec<(Paper, Vec<f32>)> = Vec::new();
    let mut skipped = 0usize;
    for (paper, vector) in candidates.iter().cloned().zip(candidate_output.vectors) {
        if vector.len() == query_dim {
            matched.push((paper, vector));
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 {
        warnings.push(format!(
            "documents were embedded with another model, re-embed needed \
             ({skipped} vektor dengan dimensi berbeda dilewati)"
        ));
    }
    if matched.is_empty() {
        return Ok(RankedCandidates {
            papers: candidates,
            warnings,
            model: Some(model),
        });
    }
    let records: Vec<VectorRecord> = matched
        .iter()
        .enumerate()
        .map(|(index, (paper, vector))| VectorRecord {
            chunk_id: index as i64,
            paper_id: paper.id.clone().unwrap_or_else(|| index.to_string()),
            vector: vector.clone(),
        })
        .collect();
    let mut store = InMemoryVectorStore::default();
    store.add(records);
    let hits = store.search(&query_vector, None, matched.len());
    let mut ranked = Vec::with_capacity(hits.len());
    for hit in hits {
        if let Some((mut paper, _)) = matched.get(hit.chunk_id as usize).cloned() {
            paper.similarity = Some(hit.score as f32);
            ranked.push(paper);
        }
    }
    Ok(RankedCandidates {
        papers: ranked,
        warnings,
        model: Some(model),
    })
}

struct SourceOutcome {
    source: Source,
    papers: Vec<Paper>,
    errors: Vec<String>,
    attempts: usize,
    cancelled: bool,
}

/// Papers from one source that have not been sent in an earlier `source_done`
/// event, deduped by normalized DOI first and normalized title otherwise.
fn incremental_new_papers(
    papers: &[Paper],
    seen_dois: &mut HashSet<String>,
    seen_titles: &mut HashSet<String>,
) -> Vec<Paper> {
    let mut new_papers = Vec::new();
    for paper in papers {
        let doi_key = paper.doi.as_deref().and_then(papers::normalize_doi);
        let title_key = papers::normalized_title(&paper.title);
        let duplicate = doi_key.as_ref().is_some_and(|key| seen_dois.contains(key))
            || (!title_key.is_empty() && seen_titles.contains(&title_key));
        if duplicate {
            continue;
        }
        if let Some(key) = &doi_key {
            seen_dois.insert(key.clone());
        }
        if !title_key.is_empty() {
            seen_titles.insert(title_key);
        }
        let mut fresh = paper.clone();
        fresh.similarity = None;
        new_papers.push(fresh);
    }
    new_papers
}

async fn run_search_inner(
    state: &AppState,
    job_id: Option<&str>,
    session_id: &str,
    request: &SearchRequest,
    events: Option<&mpsc::Sender<SearchEvent>>,
) -> Result<SearchResponse, AppError> {
    let question = request.question.trim().to_string();
    if question.is_empty() {
        return Err(AppError::BadRequest(
            "pertanyaan tidak boleh kosong".to_string(),
        ));
    }
    let category = request
        .filters
        .category
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let sources: Vec<SourceDescriptor> = SEARCH_SOURCES
        .iter()
        .filter(|source| {
            state.source_runtime.enabled(**source) && source_supports_category(**source, category)
        })
        .map(|source| SourceDescriptor {
            id: source.as_str().to_string(),
            label: source_label(*source).to_string(),
        })
        .collect();
    emit(
        events,
        SearchEvent::Started {
            session_id: session_id.to_string(),
            question: question.clone(),
            sources: sources.clone(),
        },
    )
    .await;
    let mut warnings: Vec<String> = Vec::new();

    progress(
        state,
        job_id,
        "memperluas pertanyaan dan menyiapkan varian EN/ID",
    )
    .await;
    let detected_language = query_lang::detect_language(&question);
    let expansion = match state.llm.expand_queries(&question, 4).await {
        Ok(expansion) => expansion,
        Err(err) => {
            warnings.push(format!(
                "terjemahan/ekspansi query LLM gagal ({err}); memakai query asli"
            ));
            QueryExpansion::default()
        }
    };
    let (tasks, used_fallback) = build_source_tasks(&expansion, detected_language, &question);
    let tasks: Vec<(Source, String)> = tasks
        .into_iter()
        .filter(|(source, _)| {
            state.source_runtime.enabled(*source) && source_supports_category(*source, category)
        })
        .collect();
    if used_fallback {
        warnings.push(
            "terjemahan query EN/ID tidak tersedia; memakai query asli untuk sumber tersebut"
                .to_string(),
        );
    }

    // Group query variants by source so one source emits exactly one
    // source_done/source_failed event with its collapsed warning.
    let mut grouped: Vec<(Source, Vec<String>)> = Vec::new();
    for (source, query) in tasks {
        if let Some((_, queries)) = grouped.iter_mut().find(|(existing, _)| *existing == source) {
            queries.push(query);
        } else {
            grouped.push((source, vec![query]));
        }
    }
    let total_sources = sources.len();
    let task_count: usize = grouped.iter().map(|(_, queries)| queries.len()).sum();
    progress(
        state,
        job_id,
        &format!(
            "mencari paper di {} sumber secara paralel ({} permintaan)",
            total_sources, task_count
        ),
    )
    .await;
    let use_cache = !request.rerun;
    let outcomes: Vec<SourceOutcome> = stream::iter(grouped)
        .map(|(source, queries)| async move {
            let mut papers = Vec::new();
            let mut errors = Vec::new();
            let mut cancelled = false;
            let attempts = queries.len();
            for query in queries {
                if crate::source_http::is_cancelled() {
                    cancelled = true;
                    break;
                }
                match search_source_cached(state, source, &query, category, use_cache).await {
                    Ok(mut found) => papers.append(&mut found),
                    Err(err) => {
                        if matches!(
                            &err,
                            AppError::Source(source_error)
                                if source_error.kind
                                    == crate::source_error::ErrorKind::Cancelled
                        ) {
                            cancelled = true;
                            break;
                        }
                        tracing::warn!(
                            source = source_label(source),
                            query = %truncate_chars(&query, 120),
                            error = %err,
                            "query sumber gagal"
                        );
                        errors.push(err.to_string());
                    }
                }
            }
            SourceOutcome {
                source,
                papers,
                errors,
                attempts,
                cancelled,
            }
        })
        .buffer_unordered(MAX_CONCURRENT_SOURCE_CALLS)
        .collect()
        .await;
    if crate::source_http::is_cancelled() || outcomes.iter().any(|outcome| outcome.cancelled) {
        return Err(AppError::BadRequest("pencarian dibatalkan".to_string()));
    }

    let mut papers_found: Vec<Paper> = Vec::new();
    let mut total_attempts = 0usize;
    let mut total_failures = 0usize;
    let mut seen_dois: HashSet<String> = HashSet::new();
    let mut seen_titles: HashSet<String> = HashSet::new();
    for outcome in outcomes {
        total_attempts += outcome.attempts;
        total_failures += outcome.errors.len();
        let warning = if outcome.errors.is_empty() {
            None
        } else {
            Some(collapse_source_failure(outcome.source, &outcome.errors))
        };
        if let Some(warning) = &warning {
            warnings.push(warning.clone());
        }
        let new_papers = incremental_new_papers(&outcome.papers, &mut seen_dois, &mut seen_titles);
        let source = outcome.source.as_str().to_string();
        let label = source_label(outcome.source).to_string();
        let all_failed = outcome.attempts > 0
            && outcome.errors.len() == outcome.attempts
            && outcome.papers.is_empty();
        if all_failed {
            let warning =
                warning.unwrap_or_else(|| collapse_source_failure(outcome.source, &outcome.errors));
            emit(
                events,
                SearchEvent::SourceFailed {
                    source,
                    label,
                    warning,
                    status: Some(source_status(&outcome.errors).to_string()),
                    count: Some(outcome.papers.len()),
                },
            )
            .await;
        } else {
            emit(
                events,
                SearchEvent::SourceDone {
                    source,
                    label,
                    papers: new_papers,
                    warning,
                    status: Some(source_status(&outcome.errors).to_string()),
                    count: Some(outcome.papers.len()),
                },
            )
            .await;
        }
        papers_found.extend(outcome.papers);
    }
    for notice in crate::source_log::drain_notices() {
        emit(
            events,
            SearchEvent::Notice {
                source: notice.source,
                kind: notice.kind,
                severity: notice.severity,
                message: notice.message,
            },
        )
        .await;
    }
    if total_attempts == total_failures && papers_found.is_empty() {
        return Err(AppError::External(format!(
            "semua sumber gagal: {}",
            warnings.join("; ")
        )));
    }

    let mut candidates = papers::dedupe_papers(papers_found);
    for paper in &mut candidates {
        ensure_paper_id(paper);
        if paper.language.is_none() {
            let combined = format!(
                "{} {}",
                paper.title,
                paper.abstract_text.as_deref().unwrap_or_default()
            );
            paper.language = query_lang::language_code(query_lang::detect_language(&combined))
                .map(str::to_string);
        }
    }
    papers::apply_filters(&mut candidates, &request.filters);
    if candidates.is_empty() {
        return Err(AppError::NotFound(
            "tidak ada paper yang cocok dengan pertanyaan dan filter".to_string(),
        ));
    }

    emit(
        events,
        SearchEvent::Scoring {
            candidates: candidates.len(),
        },
    )
    .await;
    progress(
        state,
        job_id,
        &format!(
            "menghitung skor kemiripan dan mengurutkan {} paper",
            candidates.len()
        ),
    )
    .await;
    let RankedCandidates {
        papers: mut ranked,
        warnings: rank_warnings,
        model: embed_model,
    } = rank_by_embedding(&state.embed, &question, candidates).await?;
    warnings.extend(rank_warnings);
    ranked.truncate(MAX_RANKED_PAPERS);

    // Search results are rendered from memory/session snapshots, but citation
    // export resolves a paper by id from SQLite. Persist every ranked result so
    // ids with arbitrary characters (e.g. DOI/URL/OAI identifiers containing
    // "/") are resolvable after the search finishes.
    if let Err(err) = store::upsert_papers(&state.db, &ranked).await {
        tracing::warn!(error = %err, "gagal menyimpan paper hasil pencarian ke database lokal");
        warnings.push(format!(
            "hasil pencarian gagal disimpan ke database lokal ({err}); ekspor sitasi memerlukan pencarian ulang"
        ));
    }

    Ok(SearchResponse {
        question,
        answer: String::new(),
        papers: ranked,
        sources: Vec::new(),
        warnings,
        reused: false,
        embed_model,
    })
}

async fn persist_search_session(
    state: &AppState,
    session_id: &str,
    request: &SearchRequest,
    response: &SearchResponse,
) {
    if session_id.is_empty() {
        return;
    }
    let filters_json = serde_json::to_string(&request.filters).ok();
    let sources_json =
        serde_json::to_string(&response.sources).unwrap_or_else(|_| "[]".to_string());
    let snapshot =
        match sessions::search_snapshot_json(request, response, Some(&state.config.llm_model)) {
            Ok(snapshot) => Some(snapshot),
            Err(err) => {
                tracing::warn!(error = %err, "gagal serialisasi snapshot pencarian");
                None
            }
        };
    let paper_ids: Vec<String> = response
        .papers
        .iter()
        .filter_map(|paper| paper.id.clone())
        .collect();
    let status = if response
        .warnings
        .iter()
        .any(|warning| warning.contains("query dilewati"))
    {
        "partial"
    } else {
        "done"
    };
    let embed_model = response
        .embed_model
        .as_deref()
        .or(Some(state.config.embed_model.as_str()));
    if let Err(err) = sessions::complete_session(
        &state.db,
        session_id,
        status,
        &response.answer,
        &sources_json,
        &paper_ids,
        filters_json.as_deref(),
        Some(&state.config.llm_model),
        embed_model,
        snapshot.as_deref(),
    )
    .await
    {
        tracing::warn!(session_id, error = %err, "gagal menyimpan sesi pencarian");
    }
}

async fn run_search_pipeline(
    state: &AppState,
    job_id: Option<&str>,
    session_id: &str,
    request: &SearchRequest,
    events: Option<&mpsc::Sender<SearchEvent>>,
) -> Result<SearchResponse, AppError> {
    match run_search_inner(state, job_id, session_id, request, events).await {
        Ok(response) => {
            persist_search_session(state, session_id, request, &response).await;
            emit(
                events,
                SearchEvent::Final {
                    session_id: session_id.to_string(),
                    response: response.clone(),
                },
            )
            .await;
            Ok(response)
        }
        Err(err) => {
            if !session_id.is_empty()
                && let Err(db_err) =
                    sessions::fail_session(&state.db, session_id, &err.to_string()).await
            {
                tracing::warn!(session_id, error = %db_err, "gagal menandai sesi gagal");
            }
            emit(
                events,
                SearchEvent::Error {
                    session_id: session_id.to_string(),
                    message: err.to_string(),
                },
            )
            .await;
            Err(err)
        }
    }
}

/// Run the search pipeline for a job (legacy non-streaming endpoint), saving
/// the session snapshot to SQLite. Errors are stored on the job instead of
/// escaping the task.
pub async fn run_search_job(state: AppState, job_id: String, request: SearchRequest) {
    let filters_json = serde_json::to_string(&request.filters).ok();
    let session_id = match sessions::create_session(
        &state.db,
        "search",
        &request.question,
        None,
        filters_json.as_deref(),
        Some(&state.config.llm_model),
        Some(&state.config.embed_model),
    )
    .await
    {
        Ok(id) => id,
        Err(err) => {
            tracing::warn!(job_id, error = %err, "gagal membuat sesi pencarian");
            String::new()
        }
    };
    match run_search_pipeline(&state, Some(&job_id), &session_id, &request, None).await {
        Ok(response) => match serde_json::to_string(&response) {
            Ok(result_json) => {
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

/// Run a streaming search until completion. The session is persisted even if
/// the client disconnects and drops the event receiver.
pub async fn run_search_stream_job(
    state: AppState,
    session_id: String,
    request: SearchRequest,
    events: mpsc::Sender<SearchEvent>,
) {
    let _ = run_search_pipeline(&state, None, &session_id, &request, Some(&events)).await;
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
            let count = body["input"]
                .as_array()
                .map(|input| input.len())
                .unwrap_or(0);
            let data: Vec<Value> = (0..count)
                .map(|index| json!({"index": index, "embedding": [1.0, 0.0, 0.0]}))
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({"data": data}))
        }
    }

    async fn test_pool() -> Option<sqlx::SqlitePool> {
        crate::db::test_pool().await.ok()
    }

    fn paper(title: &str) -> Paper {
        Paper {
            title: title.to_string(),
            source: Source::OpenAlex,
            ..Paper::default()
        }
    }

    struct RankEmbedResponder;

    impl Respond for RankEmbedResponder {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let inputs = body["input"].as_array().cloned().unwrap_or_default();
            let data: Vec<Value> = inputs
                .iter()
                .enumerate()
                .map(|(index, input)| {
                    let text = input.as_str().unwrap_or_default();
                    let embedding = if text.contains("JAUH") {
                        vec![0.0, 1.0]
                    } else {
                        vec![1.0, 0.0]
                    };
                    json!({"index": index, "embedding": embedding})
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({"data": data}))
        }
    }

    struct DimensionMismatchResponder;

    impl Respond for DimensionMismatchResponder {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let inputs = body["input"].as_array().cloned().unwrap_or_default();
            let data: Vec<Value> = inputs
                .iter()
                .enumerate()
                .map(|(index, input)| {
                    let text = input.as_str().unwrap_or_default();
                    let embedding = if text == "query" {
                        vec![1.0, 0.0]
                    } else {
                        vec![1.0, 0.0, 0.0]
                    };
                    json!({"index": index, "embedding": embedding})
                })
                .collect();
            ResponseTemplate::new(200).set_body_json(json!({"data": data}))
        }
    }

    #[test]
    fn source_tasks_choose_variant_per_source_and_fall_back() {
        let expansion = QueryExpansion {
            queries: vec!["q-orig".to_string()],
            english: vec!["q-en".to_string()],
            indonesian: vec!["q-id".to_string()],
        };
        let (tasks, fallback) = build_source_tasks(&expansion, QueryLang::Indonesian, "pertanyaan");
        assert!(!fallback);
        assert!(
            tasks
                .iter()
                .any(|(source, query)| *source == Source::OpenAlex && query == "q-en")
        );
        assert!(
            tasks
                .iter()
                .any(|(source, query)| *source == Source::Doaj && query == "q-en")
        );
        assert!(
            tasks
                .iter()
                .any(|(source, query)| *source == Source::Doaj && query == "q-id")
        );
        assert!(
            !tasks
                .iter()
                .any(|(source, query)| *source == Source::OpenAlex && query == "q-id")
        );

        let empty = QueryExpansion::default();
        let (tasks, fallback) = build_source_tasks(&empty, QueryLang::English, "original question");
        assert!(fallback);
        assert_eq!(tasks.len(), SEARCH_SOURCES.len());
        assert!(tasks.iter().all(|(_, query)| query == "original question"));
    }

    #[test]
    fn rate_limited_sources_get_at_most_two_variants_with_normalized_dedup() {
        let expansion = QueryExpansion {
            queries: vec!["Original Question".to_string()],
            english: vec![
                "  original   question ".to_string(),
                "varian kedua".to_string(),
                "varian ketiga".to_string(),
                "varian keempat".to_string(),
            ],
            indonesian: vec!["variasi bahasa indonesia".to_string()],
        };
        let (tasks, _) = build_source_tasks(&expansion, QueryLang::English, "Original Question");
        for source in [Source::Arxiv, Source::SemanticScholar] {
            let count = tasks
                .iter()
                .filter(|(existing, _)| *existing == source)
                .count();
            assert!(count <= 2, "{source:?} menerima {count} variasi query");
        }
        let arxiv_queries: Vec<&str> = tasks
            .iter()
            .filter(|(source, _)| *source == Source::Arxiv)
            .map(|(_, query)| query.as_str())
            .collect();
        assert!(!arxiv_queries.contains(&"  original   question "));

        let duplicate_expansion = QueryExpansion {
            queries: Vec::new(),
            english: vec![
                "kafein  memori".to_string(),
                "KAFEIN memori".to_string(),
                "kafein memori kerja".to_string(),
            ],
            indonesian: Vec::new(),
        };
        let (tasks, _) =
            build_source_tasks(&duplicate_expansion, QueryLang::English, "pertanyaan lain");
        let openalex_queries: Vec<&str> = tasks
            .iter()
            .filter(|(source, _)| *source == Source::OpenAlex)
            .map(|(_, query)| query.as_str())
            .collect();
        assert_eq!(
            openalex_queries,
            vec!["kafein  memori", "kafein memori kerja"],
            "query duplikat setelah normalisasi harus dikirim sekali"
        );
    }

    #[test]
    fn repeated_source_errors_collapse_into_one_warning() {
        let rate_limited = collapse_source_failure(
            Source::SemanticScholar,
            &[
                "Semantic Scholar HTTP 429 setelah 4 percobaan".to_string(),
                "Semantic Scholar HTTP 429 setelah 4 percobaan".to_string(),
                "Semantic Scholar HTTP 429 setelah 4 percobaan".to_string(),
            ],
        );
        assert_eq!(
            rate_limited,
            "Semantic Scholar: dibatasi (429), 3 query dilewati"
        );
        let network = collapse_source_failure(
            Source::Arxiv,
            &[
                "arXiv gagal dihubungi: error sending request".to_string(),
                "arXiv gagal dihubungi: error sending request".to_string(),
            ],
        );
        assert_eq!(network, "arXiv: gagal dihubungi, 2 query dilewati");
    }

    #[tokio::test]
    async fn rank_by_embedding_orders_by_cosine_and_exposes_similarity() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(RankEmbedResponder)
            .mount(&server)
            .await;
        let embed =
            EmbeddingClient::with_api_keys(server.uri(), Vec::new(), "test-model").expect("client");
        let ranked = rank_by_embedding(&embed, "query", vec![paper("JAUH"), paper("DEKAT")])
            .await
            .expect("rank");
        assert_eq!(ranked.papers[0].title, "DEKAT");
        assert!(ranked.papers[0].similarity.unwrap_or_default() > 0.9);
        assert_eq!(ranked.model.as_deref(), Some("test-model"));
        assert!(ranked.warnings.is_empty());
    }

    #[tokio::test]
    async fn rank_by_embedding_skips_dimension_mismatch_with_warning() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(DimensionMismatchResponder)
            .mount(&server)
            .await;
        let embed =
            EmbeddingClient::with_api_keys(server.uri(), Vec::new(), "test-model").expect("client");
        let ranked = rank_by_embedding(&embed, "query", vec![paper("A"), paper("B")])
            .await
            .expect("rank");
        assert_eq!(
            ranked.papers.len(),
            2,
            "kandidat fallback tetap dikembalikan"
        );
        assert!(
            ranked
                .warnings
                .iter()
                .any(|warning| warning.contains("another model"))
        );
        assert!(ranked.papers.iter().all(|item| item.similarity.is_none()));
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
        assert!(
            result.answer.is_empty(),
            "pencarian tidak boleh menganalisis LLM"
        );
        assert!(result.sources.is_empty());
        assert_eq!(result.papers.len(), 1);
        assert_eq!(result.papers[0].id.as_deref(), Some(paper_id.as_str()));
        assert_eq!(result.papers[0].pdf_url.as_deref(), Some(pdf_url.as_str()));
        assert!(
            result
                .warnings
                .iter()
                .any(|warning| warning.contains("query dilewati")),
            "sumber yang gagal harus menjadi peringatan, bukan kegagalan: {:?}",
            result.warnings
        );
        let pubmed_warnings = result
            .warnings
            .iter()
            .filter(|warning| warning.contains("PubMed"))
            .count();
        assert_eq!(
            pubmed_warnings, 1,
            "error berulang dari satu sumber harus diringkas menjadi satu baris: {:?}",
            result.warnings
        );
        assert!(
            result
                .warnings
                .iter()
                .any(|warning| warning.contains("PubMed")),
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

    #[tokio::test]
    async fn streaming_search_emits_progressive_events_and_persists_session() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let server = MockServer::start().await;
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let id_a = format!("https://openalex.org/W{suffix}a");
        let id_b = format!("https://openalex.org/W{suffix}b");
        let works = json!({
            "results": [
                {
                    "id": id_a,
                    "doi": format!("https://doi.org/10.9999/{suffix}-a"),
                    "title": "DEKAT",
                    "publication_year": 2025,
                    "authorships": [{"author": {"display_name": "Penulis A"}}],
                    "abstract_inverted_index": {"Abstrak": [0]},
                    "type": "article"
                },
                {
                    "id": id_b,
                    "doi": format!("https://doi.org/10.9999/{suffix}-b"),
                    "title": "JAUH",
                    "publication_year": 2024,
                    "authorships": [{"author": {"display_name": "Penulis B"}}],
                    "abstract_inverted_index": {"Abstrak": [0]},
                    "type": "article"
                }
            ]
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
            .respond_with(RankEmbedResponder)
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
        let question = "Apakah kafein meningkatkan memori kerja?";
        let request = SearchRequest {
            question: question.to_string(),
            filters: Filters::default(),
            answer_length: None,
            rerun: false,
        };
        let session_id = sessions::create_session(
            &pool,
            "search",
            question,
            None,
            Some("{}"),
            Some("test-model"),
            Some("test-model"),
        )
        .await
        .unwrap();
        let (sender, mut receiver) = mpsc::channel::<SearchEvent>(64);
        let response = run_search_pipeline(&state, None, &session_id, &request, Some(&sender))
            .await
            .unwrap();
        drop(sender);
        let mut events = Vec::new();
        while let Some(event) = receiver.recv().await {
            events.push(event);
        }
        assert!(matches!(events.first(), Some(SearchEvent::Started { .. })));
        assert!(matches!(events.last(), Some(SearchEvent::Final { .. })));
        let scoring_index = events
            .iter()
            .position(|event| matches!(event, SearchEvent::Scoring { .. }))
            .expect("scoring event");
        let final_index = events
            .iter()
            .position(|event| matches!(event, SearchEvent::Final { .. }))
            .expect("final event");
        assert!(scoring_index < final_index);
        assert!(
            events[..scoring_index].iter().all(|event| matches!(
                event,
                SearchEvent::Started { .. }
                    | SearchEvent::SourceDone { .. }
                    | SearchEvent::SourceFailed { .. }
                    | SearchEvent::Notice { .. }
            )),
            "semua event sumber harus sebelum scoring"
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SearchEvent::SourceFailed { warning, .. } if warning.contains("query dilewati"))),
            "sumber gagal harus mengirim source_failed"
        );
        let openalex_done = events.iter().find_map(|event| match event {
            SearchEvent::SourceDone { source, papers, .. } if source == "openalex" => {
                Some(papers.clone())
            }
            _ => None,
        });
        let openalex_papers = openalex_done.expect("source_done OpenAlex");
        assert_eq!(openalex_papers.len(), 2);
        assert!(
            openalex_papers
                .iter()
                .all(|paper| paper.similarity.is_none())
        );
        assert_eq!(
            response
                .papers
                .iter()
                .filter_map(|paper| paper.similarity)
                .collect::<Vec<_>>()
                .windows(2)
                .all(|pair| pair[0] >= pair[1]),
            true,
            "urutan final harus menurun berdasarkan skor"
        );
        assert_eq!(response.papers[0].title, "DEKAT");
        assert_eq!(response.papers[1].title, "JAUH");
        let final_session = events
            .iter()
            .find_map(|event| match event {
                SearchEvent::Final { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(final_session, session_id);
        let detail = sessions::get_session(&pool, &session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.status, "partial");
        let snapshot = detail.results.unwrap();
        assert_eq!(snapshot["results"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["results"][0]["rank"], 1);
        assert_eq!(snapshot["results"][0]["title"], "DEKAT");

        for paper_id in [&id_a, &id_b] {
            sqlx::query("DELETE FROM papers WHERE id = ?")
                .bind(paper_id)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query("DELETE FROM history WHERE id = ?")
            .bind(&session_id)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
}

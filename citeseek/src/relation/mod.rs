// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Phase 1: X & Y Relation Finder (Closed Literature-Based Discovery, no LLM).
//!
//! Queries all 8 CiteSeek sources (including local OAI-PMH `jurnal_bsi`) using
//! source-specific query plans, deduplicates candidates, and evaluates honest
//! co-occurrence evidence locally using a `±50` token window by default.

pub mod bridge;
pub mod bundle;
pub mod classify;
pub mod evidence;
pub mod query;

use std::collections::HashSet;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::AppState;
use crate::errors::AppError;
use crate::llm::ChatMessage;
use crate::models::{Filters, JobStatus, Paper, Source};
use crate::papers;
use crate::search;
use crate::source_config::source_display_name;
use crate::store;

pub use bridge::{BridgeEdge, BridgeNode, BridgePath, PaperSummary};
pub use classify::{RelationClassification, RelationLabel};
pub use evidence::{DEFAULT_WINDOW_TOKENS, HighlightSpan, RelationEvidence, RelationStatus};
pub use query::{DEFAULT_PROVIDER_PROXIMITY, RELATION_SOURCES, RelationQueryPlan};

const DEFAULT_LIMIT_PER_SOURCE: usize = 25;
const MAX_LIMIT_PER_SOURCE: usize = 100;
const RELATION_CONCURRENCY: usize = 4;
const MAX_LLM_CLASSIFY: usize = 5;
const AUTO_FILL_TIMEOUT_SECS: u64 = 20;
const AUTO_FILL_MAX_ALIASES: usize = 4;
const AUTO_FILL_MAX_SENSE_CHARS: usize = 240;
const AUTO_FILL_MAX_BRIDGE_CHARS: usize = 80;

const AUTO_FILL_SYSTEM: &str = r#"You assist a scientific literature relation finder between concept X and concept Y.
Respond ONLY with valid JSON in this exact shape:
{"aliases_x": ["..."], "aliases_y": ["..."], "sense_note": "...", "suggested_bridge": "..."}

Rules:
- aliases_x: 2 to 4 concise Indonesian and English synonyms/equivalents for concept X.
- aliases_y: 2 to 4 concise Indonesian and English synonyms/equivalents for concept Y.
- sense_note: 1 short sentence disambiguating the intended scientific context between X and Y.
- suggested_bridge: 1 short intermediate scientific concept connecting X and Y (or "" if unsure).
- Do not output markdown fences or any text outside the JSON object."#;

fn default_window_tokens() -> usize {
    DEFAULT_WINDOW_TOKENS
}

fn default_limit_per_source() -> usize {
    DEFAULT_LIMIT_PER_SOURCE
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RelationRequest {
    pub x: String,
    pub y: String,
    #[serde(default)]
    pub aliases_x: Vec<String>,
    #[serde(default)]
    pub aliases_y: Vec<String>,
    #[serde(default)]
    pub sense_note: Option<String>,
    #[serde(default)]
    pub filters: Filters,
    #[serde(default = "default_window_tokens")]
    pub window_tokens: usize,
    #[serde(default = "default_limit_per_source")]
    pub limit_per_source: usize,
    #[serde(default)]
    pub rerun: bool,
    #[serde(default)]
    pub find_bridges: bool,
    #[serde(default)]
    pub manual_bridge: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceCoverage {
    pub source: String,
    pub label: String,
    /// `"ok"`, `"limited"`, `"failed"`, or `"disabled"`.
    pub status: String,
    pub count: usize,
    pub warning: Option<String>,
    #[serde(default)]
    pub queries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RelationCard {
    pub x: String,
    pub y: String,
    pub aliases_x: Vec<String>,
    pub aliases_y: Vec<String>,
    pub sense_note: Option<String>,
    #[serde(default)]
    pub aliases_x_source: String,
    #[serde(default)]
    pub aliases_y_source: String,
    #[serde(default)]
    pub sense_note_source: String,
    #[serde(default)]
    pub manual_bridge: Option<String>,
    #[serde(default)]
    pub manual_bridge_source: String,
    pub overall_status: RelationStatus,
    pub overall_status_label: String,
    pub evidences: Vec<RelationEvidence>,
    pub coverage: Vec<SourceCoverage>,
    pub warnings: Vec<String>,
    pub total_candidates: usize,
    pub window_tokens: usize,
    pub used_llm: bool,
    #[serde(default)]
    pub llm_note: Option<String>,
    #[serde(default)]
    pub bridges: Vec<BridgePath>,
    #[serde(default)]
    pub query_warning: Option<String>,
    #[serde(default)]
    pub find_bridges: bool,
}

async fn progress(state: &AppState, job_id: Option<&str>, message: &str) {
    let Some(job_id) = job_id else {
        return;
    };
    if let Err(err) = store::update_job(&state.db, job_id, JobStatus::Running, message).await {
        tracing::warn!(job_id, error = %err, "gagal memperbarui progres job relation");
    }
}

fn paper_identity_key(paper: &Paper) -> String {
    if let Some(doi) = paper.doi.as_deref().and_then(papers::normalize_doi) {
        return format!("doi:{doi}");
    }
    let title = papers::normalized_title(&paper.title);
    if !title.is_empty() {
        return format!("title:{title}");
    }
    format!("id:{}", paper.id.as_deref().unwrap_or(""))
}

fn classify_error_status(errors: &[String]) -> &'static str {
    if errors.is_empty() {
        "ok"
    } else if errors.iter().any(|e| {
        e.contains("HTTP 429")
            || e.contains("HTTP 409")
            || e.contains("kuota")
            || e.contains("dibatasi")
            || e.contains("circuit breaker")
    }) {
        "limited"
    } else {
        "failed"
    }
}

struct SourceFetchOutcome {
    source: Source,
    papers: Vec<Paper>,
    errors: Vec<String>,
    disabled: bool,
    queries: Vec<String>,
}

#[derive(Debug, Clone)]
struct ResolvedParams {
    aliases_x: Vec<String>,
    aliases_x_source: &'static str,
    aliases_y: Vec<String>,
    aliases_y_source: &'static str,
    sense_note: Option<String>,
    sense_note_source: &'static str,
    manual_bridge: Option<String>,
    manual_bridge_source: &'static str,
    used_llm: bool,
    llm_note: Option<String>,
}

fn clean_aliases_list(raw: &[String], exclude: &str) -> Vec<String> {
    let exclude_lower = exclude.trim().to_lowercase();
    let mut out = Vec::new();
    for item in raw {
        let cleaned = item.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            continue;
        }
        let lower = cleaned.to_lowercase();
        if lower == exclude_lower || out.iter().any(|e: &String| e.to_lowercase() == lower) {
            continue;
        }
        out.push(cleaned);
        if out.len() >= AUTO_FILL_MAX_ALIASES {
            break;
        }
    }
    out
}

fn clean_json_aliases(value: Option<&Value>, exclude: &str) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let strings: Vec<String> = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    clean_aliases_list(&strings, exclude)
}

fn clean_short_text(value: Option<&Value>, max_chars: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max_chars).collect())
}

/// Merge LLM-suggested JSON into user request fields without ever overwriting
/// fields manually supplied by the user.
fn merge_autofill(
    x: &str,
    y: &str,
    request: &RelationRequest,
    suggestion: Option<&Value>,
) -> ResolvedParams {
    let user_ax = clean_aliases_list(&request.aliases_x, x);
    let user_ay = clean_aliases_list(&request.aliases_y, y);
    let user_sense = request
        .sense_note
        .as_deref()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty());
    let user_bridge = request
        .manual_bridge
        .as_deref()
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty());

    let mut used_llm = false;

    let (aliases_x, aliases_x_source) = if !user_ax.is_empty() {
        (user_ax, "manual")
    } else if let Some(val) = suggestion {
        let generated = clean_json_aliases(val.get("aliases_x"), x);
        if !generated.is_empty() {
            used_llm = true;
            (generated, "llm")
        } else {
            (Vec::new(), "none")
        }
    } else {
        (Vec::new(), "none")
    };

    let (aliases_y, aliases_y_source) = if !user_ay.is_empty() {
        (user_ay, "manual")
    } else if let Some(val) = suggestion {
        let generated = clean_json_aliases(val.get("aliases_y"), y);
        if !generated.is_empty() {
            used_llm = true;
            (generated, "llm")
        } else {
            (Vec::new(), "none")
        }
    } else {
        (Vec::new(), "none")
    };

    let (sense_note, sense_note_source) = if user_sense.is_some() {
        (user_sense, "manual")
    } else if let Some(val) = suggestion {
        let generated = clean_short_text(val.get("sense_note"), AUTO_FILL_MAX_SENSE_CHARS);
        if generated.is_some() {
            used_llm = true;
            (generated, "llm")
        } else {
            (None, "none")
        }
    } else {
        (None, "none")
    };

    let (manual_bridge, manual_bridge_source) = if user_bridge.is_some() {
        (user_bridge, "manual")
    } else if request.find_bridges
        && let Some(val) = suggestion
    {
        let generated = clean_short_text(val.get("suggested_bridge"), AUTO_FILL_MAX_BRIDGE_CHARS);
        if generated.is_some() {
            used_llm = true;
            (generated, "llm")
        } else {
            (None, "none")
        }
    } else {
        (None, "none")
    };

    ResolvedParams {
        aliases_x,
        aliases_x_source,
        aliases_y,
        aliases_y_source,
        sense_note,
        sense_note_source,
        manual_bridge,
        manual_bridge_source,
        used_llm,
        llm_note: None,
    }
}

async fn llm_available(state: &AppState) -> bool {
    if state.llm.is_likely_configured() {
        return true;
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM ai_providers WHERE role = 'llm' AND is_enabled = 1",
    )
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .unwrap_or(0)
        > 0
}

async fn resolve_params_with_llm(
    state: &AppState,
    job_id: Option<&str>,
    x: &str,
    y: &str,
    request: &RelationRequest,
    has_llm: bool,
) -> ResolvedParams {
    let mut base = merge_autofill(x, y, request, None);
    let need_ax = base.aliases_x.is_empty();
    let need_ay = base.aliases_y.is_empty();
    let need_sense = base.sense_note.is_none();
    let need_bridge = request.find_bridges && base.manual_bridge.is_none();
    if !(need_ax || need_ay || need_sense || need_bridge) {
        return base;
    }
    if !has_llm {
        base.llm_note = Some("LLM belum dikonfigurasi".to_string());
        return base;
    }
    progress(
        state,
        job_id,
        &format!("menyiapkan sinonim & konteks untuk \"{x}\" & \"{y}\""),
    )
    .await;
    let prompt = format!(
        "Concept X: {x}\nConcept Y: {y}\nNeed suggested_bridge: {need_bridge}\nGenerate JSON."
    );
    let messages = vec![
        ChatMessage::system(AUTO_FILL_SYSTEM),
        ChatMessage::user(prompt),
    ];
    let mut llm_note: Option<String> = None;
    let suggestion = match tokio::time::timeout(
        Duration::from_secs(AUTO_FILL_TIMEOUT_SECS),
        state.llm.chat_json_with_repair(&messages),
    )
    .await
    {
        Ok(Ok(val)) => Some(val),
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "auto-fill relation LLM gagal; lanjut dengan input asli");
            let msg = err.to_string();
            let short = if msg.to_ascii_lowercase().contains("json") {
                "output LLM bukan JSON valid".to_string()
            } else {
                format!(
                    "auto-fill LLM gagal: {}",
                    msg.chars().take(80).collect::<String>()
                )
            };
            llm_note = Some(short);
            None
        }
        Err(_) => {
            tracing::warn!("auto-fill relation LLM timeout; lanjut dengan input asli");
            llm_note = Some(format!(
                "auto-fill LLM timeout (>{AUTO_FILL_TIMEOUT_SECS}d)"
            ));
            None
        }
    };
    let mut merged = merge_autofill(x, y, request, suggestion.as_ref());
    if !merged.used_llm && llm_note.is_none() && suggestion.is_some() {
        llm_note = Some("LLM tidak mengembalikan field yang dibutuhkan".to_string());
    }
    merged.llm_note = llm_note;
    merged
}

/// Run the direct X & Y Relation Finder across all 8 sources, optionally
/// auto-filling empty aliases/sense/bridge via LLM with safe fallback.
pub async fn run_relation(
    state: &AppState,
    job_id: Option<&str>,
    request: &RelationRequest,
) -> Result<RelationCard, AppError> {
    let x = request.x.trim().to_string();
    let y = request.y.trim().to_string();
    if x.is_empty() || y.is_empty() {
        return Err(AppError::BadRequest(
            "konsep X dan Y tidak boleh kosong".to_string(),
        ));
    }
    let has_llm = llm_available(state).await;
    let resolved = resolve_params_with_llm(state, job_id, &x, &y, request, has_llm).await;
    let effective_request = RelationRequest {
        aliases_x: resolved.aliases_x.clone(),
        aliases_y: resolved.aliases_y.clone(),
        sense_note: resolved.sense_note.clone(),
        manual_bridge: resolved.manual_bridge.clone(),
        ..request.clone()
    };
    let x_terms = query::collect_terms(&x, &resolved.aliases_x);
    let y_terms = query::collect_terms(&y, &resolved.aliases_y);
    let window_tokens = if request.window_tokens == 0 {
        DEFAULT_WINDOW_TOKENS
    } else {
        request.window_tokens.min(300)
    };
    let limit = request.limit_per_source.clamp(1, MAX_LIMIT_PER_SOURCE);
    let category = request
        .filters
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let use_cache = !request.rerun;

    let mut used_llm = resolved.used_llm;

    progress(
        state,
        job_id,
        &format!("mencari bukti hubungan \"{x}\" & \"{y}\" di 8 sumber"),
    )
    .await;

    let outcomes: Vec<SourceFetchOutcome> = stream::iter(RELATION_SOURCES.iter().copied())
        .map(|source| {
            let state = state.clone();
            let x_val = x.clone();
            let y_val = y.clone();
            let ax = resolved.aliases_x.clone();
            let ay = resolved.aliases_y.clone();
            let category = category.map(str::to_string);
            async move {
                if !state.source_runtime.enabled(source) {
                    return SourceFetchOutcome {
                        source,
                        papers: Vec::new(),
                        errors: Vec::new(),
                        disabled: true,
                        queries: Vec::new(),
                    };
                }
                let plan = query::build_query_plan(
                    source,
                    &x_val,
                    &y_val,
                    &ax,
                    &ay,
                    Some(DEFAULT_PROVIDER_PROXIMITY),
                );
                let mut papers = Vec::new();
                let mut errors = Vec::new();
                let mut sent_queries = Vec::new();
                match plan {
                    RelationQueryPlan::Queries(queries) => {
                        for q in queries {
                            sent_queries.push(q.clone());
                            match search::search_source_cached_with_limit(
                                &state,
                                source,
                                &q,
                                category.as_deref(),
                                limit,
                                use_cache,
                            )
                            .await
                            {
                                Ok(mut found) => papers.append(&mut found),
                                Err(err) => errors.push(err.to_string()),
                            }
                        }
                    }
                    RelationQueryPlan::LocalIntersect { x_terms, y_terms } => {
                        let mut x_hits: Vec<Paper> = Vec::new();
                        let mut y_hits: Vec<Paper> = Vec::new();
                        for term in x_terms {
                            sent_queries.push(format!("X: {term}"));
                            match search::search_source_cached_with_limit(
                                &state,
                                source,
                                &term,
                                category.as_deref(),
                                limit,
                                use_cache,
                            )
                            .await
                            {
                                Ok(mut found) => x_hits.append(&mut found),
                                Err(err) => errors.push(err.to_string()),
                            }
                        }
                        for term in y_terms {
                            sent_queries.push(format!("Y: {term}"));
                            match search::search_source_cached_with_limit(
                                &state,
                                source,
                                &term,
                                category.as_deref(),
                                limit,
                                use_cache,
                            )
                            .await
                            {
                                Ok(mut found) => y_hits.append(&mut found),
                                Err(err) => errors.push(err.to_string()),
                            }
                        }
                        let y_keys: HashSet<String> =
                            y_hits.iter().map(paper_identity_key).collect();
                        for hit in x_hits {
                            if y_keys.contains(&paper_identity_key(&hit)) {
                                papers.push(hit);
                            }
                        }
                    }
                }
                SourceFetchOutcome {
                    source,
                    papers,
                    errors,
                    disabled: false,
                    queries: sent_queries,
                }
            }
        })
        .buffer_unordered(RELATION_CONCURRENCY)
        .collect()
        .await;

    let mut coverage: Vec<SourceCoverage> = Vec::with_capacity(RELATION_SOURCES.len());
    let mut warnings: Vec<String> = Vec::new();
    let mut all_papers: Vec<Paper> = Vec::new();

    for source in RELATION_SOURCES {
        let Some(outcome) = outcomes.iter().find(|o| o.source == *source) else {
            continue;
        };
        let label = source_display_name(*source).to_string();
        if outcome.disabled {
            coverage.push(SourceCoverage {
                source: source.as_str().to_string(),
                label,
                status: "disabled".to_string(),
                count: 0,
                warning: Some("sumber dinonaktifkan di pengaturan".to_string()),
                queries: Vec::new(),
            });
            continue;
        }
        let status = if outcome.errors.is_empty() {
            "ok".to_string()
        } else if !outcome.papers.is_empty() {
            // Partial success (e.g. one query variant hit a limit)
            "limited".to_string()
        } else {
            classify_error_status(&outcome.errors).to_string()
        };
        let warning = if outcome.errors.is_empty() {
            None
        } else {
            let msg = format!("{}: {}", label, outcome.errors.join("; "));
            warnings.push(msg.clone());
            Some(msg)
        };
        coverage.push(SourceCoverage {
            source: source.as_str().to_string(),
            label,
            status,
            count: outcome.papers.len(),
            warning,
            queries: outcome.queries.clone(),
        });
        all_papers.extend(outcome.papers.clone());
    }

    let mut deduped = papers::dedupe_papers(all_papers);
    for paper in &mut deduped {
        search::ensure_paper_id(paper);
    }
    papers::apply_filters(&mut deduped, &request.filters);
    let total_candidates = deduped.len();

    progress(
        state,
        job_id,
        &format!("memeriksa co-occurrence lokal (±{window_tokens} token) pada {total_candidates} kandidat"),
    )
    .await;

    let mut evidences: Vec<RelationEvidence> = deduped
        .iter()
        .filter_map(|paper| evidence::evaluate_paper(paper, &x_terms, &y_terms, window_tokens))
        .collect();

    // Sort: DitemukanLangsung -> DisebutBersama -> CocokBelumDiperiksa,
    // then higher balanced relevance_score, then closest token distance.
    evidences.sort_by(|a, b| {
        let rank = |ev: &RelationEvidence| match ev.status {
            RelationStatus::DitemukanLangsung => 0u8,
            RelationStatus::DisebutBersama => 1u8,
            RelationStatus::CocokBelumDiperiksa => 2u8,
            RelationStatus::TidakAdaBukti => 3u8,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| {
                b.relevance_score
                    .partial_cmp(&a.relevance_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                a.token_distance
                    .unwrap_or(usize::MAX)
                    .cmp(&b.token_distance.unwrap_or(usize::MAX))
            })
    });

    // Optional LLM relation classification for top verified candidates.
    if has_llm {
        let mut classified = 0usize;
        for ev in evidences.iter_mut() {
            if classified >= MAX_LLM_CLASSIFY {
                break;
            }
            if !matches!(
                ev.status,
                RelationStatus::DitemukanLangsung | RelationStatus::DisebutBersama
            ) {
                continue;
            }
            let text = match ev.paper.abstract_text.as_deref().map(str::trim) {
                Some(abs) if !abs.is_empty() => format!("{}. {}", ev.paper.title.trim(), abs),
                _ => ev.snippet.clone().unwrap_or_else(|| ev.paper.title.clone()),
            };
            if let Some(cls) = classify::classify_evidence(&state.llm, &x, &y, &text).await {
                ev.classification = Some(cls);
                used_llm = true;
                classified += 1;
            }
        }
    }

    // Persist candidate papers so citation export works immediately.
    let to_persist: Vec<Paper> = evidences.iter().map(|ev| ev.paper.clone()).collect();
    if !to_persist.is_empty()
        && let Err(err) = store::upsert_papers(&state.db, &to_persist).await
    {
        tracing::warn!(error = %err, "gagal menyimpan paper hasil relation ke database lokal");
    }

    let overall_status = if evidences
        .iter()
        .any(|e| e.status == RelationStatus::DitemukanLangsung)
    {
        RelationStatus::DitemukanLangsung
    } else if evidences
        .iter()
        .any(|e| e.status == RelationStatus::DisebutBersama)
    {
        RelationStatus::DisebutBersama
    } else if evidences
        .iter()
        .any(|e| e.status == RelationStatus::CocokBelumDiperiksa)
    {
        RelationStatus::CocokBelumDiperiksa
    } else {
        RelationStatus::TidakAdaBukti
    };

    let has_direct_evidence = evidences.iter().any(|e| {
        matches!(
            e.status,
            RelationStatus::DitemukanLangsung | RelationStatus::DisebutBersama
        )
    });
    let has_manual_bridge = effective_request
        .manual_bridge
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let bridges = if !has_direct_evidence || effective_request.find_bridges || has_manual_bridge {
        bridge::discover_bridges(
            state,
            job_id,
            &effective_request,
            &x_terms,
            &y_terms,
            window_tokens,
        )
        .await?
    } else {
        Vec::new()
    };

    let has_indonesian_signal = query::looks_indonesian(&x) || query::looks_indonesian(&y);
    let missing_english_alias = query::best_english_alias(&resolved.aliases_x).is_none()
        || query::best_english_alias(&resolved.aliases_y).is_none();
    let query_warning = if !has_llm && has_indonesian_signal && missing_english_alias {
        Some("LLM tidak aktif; pencarian internasional dapat memakai istilah asli untuk konsep tanpa padanan Inggris. Tambahkan padanan Inggris di kolom Padanan X/Y untuk memperluas pencarian.".to_string())
    } else {
        None
    };

    Ok(RelationCard {
        x,
        y,
        aliases_x: resolved.aliases_x,
        aliases_y: resolved.aliases_y,
        sense_note: resolved.sense_note,
        aliases_x_source: resolved.aliases_x_source.to_string(),
        aliases_y_source: resolved.aliases_y_source.to_string(),
        sense_note_source: resolved.sense_note_source.to_string(),
        manual_bridge: resolved.manual_bridge,
        manual_bridge_source: resolved.manual_bridge_source.to_string(),
        overall_status,
        overall_status_label: overall_status.label_id().to_string(),
        evidences,
        coverage,
        warnings,
        total_candidates,
        window_tokens,
        used_llm,
        llm_note: if used_llm { None } else { resolved.llm_note },
        bridges,
        query_warning,
        find_bridges: effective_request.find_bridges,
    })
}

/// Run the relation job asynchronously, record it in `history` (so it appears
/// in `/riwayat`), and persist its result/error in `jobs`.
pub async fn run_relation_job(state: AppState, job_id: String, request: RelationRequest) {
    let question = format!("{} & {}", request.x.trim(), request.y.trim());
    let filters_json = serde_json::to_string(&request.filters).ok();
    let session_id = match crate::sessions::create_session(
        &state.db,
        "relation",
        &question,
        None,
        filters_json.as_deref(),
        Some(&state.config.llm_model),
        Some(&state.config.embed_model),
    )
    .await
    {
        Ok(id) => Some(id),
        Err(err) => {
            tracing::warn!(job_id, error = %err, "gagal membuat sesi riwayat untuk relation");
            None
        }
    };

    match run_relation(&state, Some(&job_id), &request).await {
        Ok(card) => match serde_json::to_string(&card) {
            Ok(result_json) => {
                if let Err(err) =
                    store::finish_job(&state.db, &job_id, "selesai", &result_json).await
                {
                    tracing::error!(job_id, error = %err, "gagal menyimpan hasil job relation");
                }
                if let Some(sid) = session_id.as_deref() {
                    let summary = format!(
                        "{} — {} kandidat, {} bukti langsung, {} jembatan (jendela ±{} token{}).",
                        card.overall_status_label,
                        card.total_candidates,
                        card.evidences.len(),
                        card.bridges.len(),
                        card.window_tokens,
                        if card.used_llm {
                            ", dengan LLM"
                        } else {
                            ", tanpa LLM"
                        }
                    );
                    let paper_ids: Vec<String> = card
                        .evidences
                        .iter()
                        .filter_map(|e| e.paper.id.clone())
                        .collect();
                    let paper_ids_json =
                        serde_json::to_string(&paper_ids).unwrap_or_else(|_| "[]".to_string());
                    if let Err(err) = sqlx::query(
                        "UPDATE history SET answer = ?, paper_ids_json = ?, status = 'done', \
                         results_json = ? WHERE id = ?",
                    )
                    .bind(&summary)
                    .bind(&paper_ids_json)
                    .bind(&result_json)
                    .bind(sid)
                    .execute(&state.db)
                    .await
                    {
                        tracing::warn!(session_id = sid, error = %err, "gagal menyimpan riwayat relation");
                    }
                }
            }
            Err(err) => {
                let msg = format!("gagal serialisasi hasil relation: {err}");
                let _ = store::fail_job(&state.db, &job_id, "gagal", &msg).await;
                if let Some(sid) = session_id.as_deref() {
                    let _ = crate::sessions::fail_session(&state.db, sid, &msg).await;
                }
            }
        },
        Err(err) => {
            let msg = err.to_string();
            if let Err(db_err) = store::fail_job(&state.db, &job_id, "gagal", &msg).await {
                tracing::error!(job_id, error = %db_err, "gagal menyimpan error job relation");
            }
            if let Some(sid) = session_id.as_deref() {
                let _ = crate::sessions::fail_session(&state.db, sid, &msg).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn autofill_preserves_manual_fields_and_fills_only_empty() {
        let req = RelationRequest {
            x: "tempe".to_string(),
            y: "mood".to_string(),
            aliases_x: vec!["tempeh".to_string()],
            aliases_y: Vec::new(),
            sense_note: None,
            find_bridges: true,
            manual_bridge: None,
            ..RelationRequest::default()
        };
        let suggestion = json!({
            "aliases_x": ["soy cake", "fermented soybean"],
            "aliases_y": ["suasana hati", "affect", "mood", "emotional state", "extra"],
            "sense_note": "Konteks pangan fermentasi kedelai dan kesehatan mental.",
            "suggested_bridge": "tryptophan"
        });
        let merged = merge_autofill("tempe", "mood", &req, Some(&suggestion));
        assert_eq!(merged.aliases_x, vec!["tempeh".to_string()]);
        assert_eq!(merged.aliases_x_source, "manual");
        assert_eq!(
            merged.aliases_y,
            vec!["suasana hati", "affect", "emotional state", "extra"]
        );
        assert_eq!(merged.aliases_y_source, "llm");
        assert_eq!(merged.sense_note_source, "llm");
        assert!(merged.sense_note.is_some());
        assert_eq!(merged.manual_bridge.as_deref(), Some("tryptophan"));
        assert_eq!(merged.manual_bridge_source, "llm");
        assert!(merged.used_llm);
    }

    #[test]
    fn autofill_ignores_suggested_bridge_when_find_bridges_false() {
        let req = RelationRequest {
            x: "tempe".to_string(),
            y: "mood".to_string(),
            find_bridges: false,
            ..RelationRequest::default()
        };
        let suggestion = json!({
            "aliases_x": ["tempeh"],
            "aliases_y": ["suasana hati"],
            "sense_note": "Konteks gizi dan psikologi.",
            "suggested_bridge": "serotonin"
        });
        let merged = merge_autofill("tempe", "mood", &req, Some(&suggestion));
        assert_eq!(merged.manual_bridge, None);
        assert_eq!(merged.manual_bridge_source, "none");
    }

    #[test]
    fn autofill_fallback_without_llm_keeps_clean_empty_fields() {
        let req = RelationRequest {
            x: "tempe".to_string(),
            y: "mood".to_string(),
            ..RelationRequest::default()
        };
        let merged = merge_autofill("tempe", "mood", &req, None);
        assert!(merged.aliases_x.is_empty());
        assert!(merged.aliases_y.is_empty());
        assert!(merged.sense_note.is_none());
        assert_eq!(merged.aliases_x_source, "none");
        assert!(!merged.used_llm);
    }
}

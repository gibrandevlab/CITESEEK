// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Multi-hop bridge discovery (max 2 hops) for X & Y Relation Finder.
//!
//! Only executed when direct evidence is empty or when the user explicitly
//! requests bridge search / supplies a `manual_bridge`. Every bridge path is
//! labeled as a hypothesis (`"hipotesis_tidak_langsung"`) and every edge
//! carries a verified snippet from the matching title/abstract.

use std::collections::{HashMap, HashSet};

use futures::stream::{self, StreamExt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::errors::AppError;
use crate::models::{JobStatus, Paper, Source};
use crate::papers;
use crate::relation::evidence::{self, RelationStatus};
use crate::relation::{RelationRequest, query};
use crate::search;
use crate::store;

/// Hard upper bound on hop count (`1`: X->B->Y, `2`: X->B1->B2->Y).
pub const MAX_HOP_COUNT: u8 = 2;
/// Maximum number of bridge candidates evaluated per run.
pub const MAX_BRIDGE_CANDIDATES: usize = 12;
/// Top candidates taken from X and Y pools for 2-hop pairing.
const TOP_2HOP_PER_SIDE: usize = 10;
/// Limit per source when fetching single-concept pools X and Y.
const BRIDGE_FETCH_LIMIT: usize = 15;
/// Sources used for rate-limit-friendly bridge pool retrieval.
const BRIDGE_POOL_SOURCES: &[Source] = &[
    Source::OpenAlex,
    Source::EuropePmc,
    Source::Crossref,
    Source::JurnalBsi,
];

/// Status string required for all bridge paths.
pub const BRIDGE_STATUS: &str = "hipotesis_tidak_langsung";
/// Human-readable Indonesian label required for all bridge paths.
pub const BRIDGE_STATUS_LABEL: &str = "[Hipotesis / Jembatan Tidak Langsung]";

/// Stopwords and overly generic academic hubs filtered out of bridge extraction.
const STOPWORDS_AND_HUBS: &[&str] = &[
    // English stopwords
    "the",
    "and",
    "for",
    "that",
    "this",
    "with",
    "from",
    "are",
    "was",
    "were",
    "been",
    "being",
    "have",
    "has",
    "had",
    "does",
    "did",
    "not",
    "but",
    "into",
    "about",
    "over",
    "under",
    "more",
    "most",
    "less",
    "such",
    "than",
    "then",
    "also",
    "very",
    "only",
    "both",
    "each",
    "other",
    "between",
    "through",
    "during",
    "before",
    "after",
    "above",
    "below",
    "while",
    "where",
    "which",
    "when",
    "what",
    "who",
    "how",
    "why",
    "can",
    "may",
    "might",
    "could",
    "would",
    "should",
    "will",
    "their",
    "there",
    "these",
    "those",
    "them",
    "they",
    "our",
    "your",
    "his",
    "her",
    "its",
    "all",
    "any",
    "some",
    "many",
    "much",
    "well",
    "used",
    "use",
    "using",
    "found",
    "show",
    "shown",
    "shows",
    "high",
    "higher",
    "low",
    "lower",
    "new",
    "two",
    "three",
    "one",
    "per",
    "among",
    "within",
    "without",
    "however",
    "therefore",
    "thus",
    "based",
    "associated",
    "significantly",
    "significant",
    "compared",
    "different",
    "various",
    "related",
    "potential",
    "important",
    "present",
    "current",
    "total",
    "mean",
    "rate",
    "level",
    "levels",
    "group",
    "groups",
    "time",
    "year",
    "years",
    "case",
    "cases",
    "type",
    "types",
    "number",
    "role",
    "factor",
    "factors",
    // Generic research hubs
    "study",
    "studies",
    "result",
    "results",
    "method",
    "methods",
    "methodology",
    "analysis",
    "research",
    "paper",
    "article",
    "journal",
    "review",
    "data",
    "dataset",
    "model",
    "models",
    "system",
    "systems",
    "approach",
    "proposed",
    "effect",
    "effects",
    "impact",
    "evaluate",
    "evaluation",
    "performance",
    "objective",
    "objectives",
    "conclusion",
    "conclusions",
    "background",
    "introduction",
    "discussion",
    "experiment",
    "experimental",
    "clinical",
    "patient",
    "patients",
    "sample",
    "samples",
    "test",
    "testing",
    "finding",
    "findings",
    "indonesia",
    "indonesian",
    "university",
    "journal",
    "author",
    "authors",
    // Indonesian stopwords & hubs
    "yang",
    "dan",
    "dari",
    "untuk",
    "dengan",
    "pada",
    "dalam",
    "adalah",
    "ini",
    "itu",
    "tidak",
    "akan",
    "atau",
    "sebagai",
    "oleh",
    "tentang",
    "terhadap",
    "sebuah",
    "para",
    "dapat",
    "lebih",
    "juga",
    "serta",
    "secara",
    "karena",
    "hingga",
    "antara",
    "sehingga",
    "namun",
    "tetapi",
    "bahwa",
    "tersebut",
    "melalui",
    "berbasis",
    "hasil",
    "metode",
    "penelitian",
    "analisis",
    "sistem",
    "data",
    "studi",
    "pengaruh",
    "penerapan",
    "penggunaan",
    "perancangan",
    "pengembangan",
    "evaluasi",
    "kesimpulan",
    "tujuan",
    "abstrak",
    "jurnal",
    "faktor",
    "tingkat",
    "proses",
    // Indonesian generic verbs, adjectives & boilerplate hubs
    "menggunakan",
    "meningkatkan",
    "mampu",
    "membuat",
    "memberikan",
    "melakukan",
    "mendapatkan",
    "menghasilkan",
    "membantu",
    "memiliki",
    "menjadi",
    "membutuhkan",
    "menunjukkan",
    "menyebabkan",
    "diketahui",
    "digunakan",
    "dilakukan",
    "diberikan",
    "dihasilkan",
    "ditemukan",
    "diharapkan",
    "bertujuan",
    "mempermudah",
    "mengurangi",
    "mempengaruhi",
    "menentukan",
    "mengetahui",
    "mengelola",
    "menganalisis",
    "merancang",
    "membangun",
    "berdasarkan",
    "merupakan",
    "berbeda",
    "lainnya",
    "seperti",
    "setiap",
    "semua",
    "bisa",
    "belum",
    "sudah",
    "telah",
    "masih",
    "sangat",
    "cukup",
    "kurang",
    "tinggi",
    "rendah",
    "baik",
    "baru",
    "utama",
    "penting",
    "khusus",
    "umum",
    "beberapa",
    "banyak",
    "sedikit",
    "berbagai",
    "terkait",
    "sesuai",
    "upaya",
    "kegiatan",
    "bidang",
    "masalah",
    "solusi",
    "kondisi",
    "keadaan",
    "jumlah",
    "nilai",
    "cara",
    "tahap",
    "bagian",
    "bentuk",
    "jenis",
    "salah",
    "satu",
    "tiga",
    "hanya",
    "bahkan",
    "yaitu",
    "yakni",
    "maupun",
    "supaya",
    "agar",
    "sebelum",
    "sesudah",
    "setelah",
    "selama",
    "tanpa",
    "melainkan",
    "walaupun",
    "meskipun",
    "apabila",
    "ketika",
    "saat",
    "waktu",
    "tahun",
    "bulan",
    "hari",
    "kota",
    "desa",
    "negara",
    "masyarakat",
    "orang",
    "sampel",
    "variabel",
    "indikator",
    "responden",
    "kuesioner",
    "wawancara",
    "observasi",
    "pengukuran",
    "pengujian",
    "validasi",
    "implementasi",
    "efektivitas",
    "efisiensi",
    "kualitas",
    "kinerja",
    "kebutuhan",
    "kendala",
    "peluang",
    "potensi",
    "manfaat",
    "dampak",
    "peran",
    "fungsi",
    "konsep",
    "teori",
    "model",
    "kerangka",
    "pendekatan",
    "strategi",
    "teknik",
    "program",
    "paling",
    "dalam",
];

/// Compact paper reference embedded inside a `BridgeEdge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PaperSummary {
    pub id: Option<String>,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<i32>,
    pub journal: Option<String>,
    pub doi: Option<String>,
    #[serde(default)]
    pub pdf_url: Option<String>,
    pub url: Option<String>,
    pub source: String,
    #[serde(default)]
    pub language: Option<String>,
}

impl From<&Paper> for PaperSummary {
    fn from(paper: &Paper) -> Self {
        Self {
            id: paper.id.clone(),
            title: paper.title.clone(),
            authors: paper.authors.clone(),
            year: paper.year,
            journal: paper.journal.clone(),
            doi: paper.doi.clone(),
            pdf_url: paper.pdf_url.clone(),
            url: paper.url.clone(),
            source: paper.source.as_str().to_string(),
            language: paper.language.clone(),
        }
    }
}

/// Node in a bridge graph chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BridgeNode {
    pub label: String,
    pub paper_id: Option<String>,
    pub title: String,
    pub source: String,
}

/// Single verified link between two concepts, backed by a snippet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BridgeEdge {
    pub from: String,
    pub to: String,
    pub snippet: String,
    pub paper: PaperSummary,
}

/// Candidate indirect relation path (`hop_count <= 2`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BridgePath {
    pub hop_count: u8,
    pub edges: Vec<BridgeEdge>,
    pub score: f32,
    pub status: String,
    pub status_label: String,
}

/// Apply honest hop-count penalty so direct evidence (1.0) > 1-hop (0.85) > 2-hop (0.65).
fn hop_penalty(hop_count: u8) -> f32 {
    match hop_count {
        1 => 0.85,
        2 => 0.65,
        _ => 0.5,
    }
}

impl BridgePath {
    pub fn new(hop_count: u8, edges: Vec<BridgeEdge>, score: f32) -> Option<Self> {
        if hop_count == 0 || hop_count > MAX_HOP_COUNT || edges.is_empty() {
            return None;
        }
        let adjusted = (score.clamp(0.0, 1.0) * hop_penalty(hop_count)).clamp(0.0, 1.0);
        Some(Self {
            hop_count,
            edges,
            score: adjusted,
            status: BRIDGE_STATUS.to_string(),
            status_label: BRIDGE_STATUS_LABEL.to_string(),
        })
    }
}

fn is_stopword_or_hub(token: &str) -> bool {
    if token.len() < 4 || token.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    STOPWORDS_AND_HUBS.contains(&token)
}

fn normalize_excluded_tokens(terms: &[String]) -> HashSet<String> {
    let mut set = HashSet::new();
    for term in terms {
        for tok in term
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .filter(|t| !t.is_empty())
        {
            set.insert(tok.to_string());
        }
    }
    set
}

/// Extract clean candidate bridge terms (unigrams & bigrams) from a pool of
/// papers along with document frequency counts.
pub fn extract_candidate_terms(
    papers: &[Paper],
    excluded_terms: &[String],
) -> HashMap<String, usize> {
    let excluded = normalize_excluded_tokens(excluded_terms);
    let mut df: HashMap<String, usize> = HashMap::new();

    for paper in papers {
        let combined = format!(
            "{} {}",
            paper.title,
            paper.abstract_text.as_deref().unwrap_or("")
        );
        let tokens: Vec<String> = combined
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .map(|t| t.trim_matches('-').to_string())
            .filter(|t| !t.is_empty())
            .collect();

        let mut seen_in_paper: HashSet<String> = HashSet::new();
        for tok in &tokens {
            if is_stopword_or_hub(tok) || excluded.contains(tok) {
                continue;
            }
            seen_in_paper.insert(tok.clone());
        }
        // Simple adjacent bigrams where both parts are informative.
        for pair in tokens.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if is_stopword_or_hub(a)
                || is_stopword_or_hub(b)
                || excluded.contains(a)
                || excluded.contains(b)
            {
                continue;
            }
            seen_in_paper.insert(format!("{a} {b}"));
        }
        for term in seen_in_paper {
            *df.entry(term).or_insert(0) += 1;
        }
    }
    df
}

/// Score one verified edge between `from_terms` and `to_terms` on a paper pool.
/// Returns `(score, BridgeEdge)` for the strongest verified paper match.
fn best_verified_edge(
    pool: &[Paper],
    from_label: &str,
    from_terms: &[String],
    to_label: &str,
    to_terms: &[String],
    window_tokens: usize,
) -> Option<(f32, BridgeEdge)> {
    let mut best: Option<(f32, BridgeEdge)> = None;
    for paper in pool {
        let Some(ev) = evidence::evaluate_paper(paper, from_terms, to_terms, window_tokens) else {
            continue;
        };
        if !matches!(
            ev.status,
            RelationStatus::DitemukanLangsung | RelationStatus::DisebutBersama
        ) {
            continue;
        }
        let Some(snippet) = ev.snippet else {
            continue;
        };
        if snippet.trim().is_empty() {
            continue;
        }
        // Score in (0.0, 1.0]: same-sentence gets boost, closer token distance scores higher.
        let dist = ev.token_distance.unwrap_or(window_tokens) as f32;
        let max_w = window_tokens.max(1) as f32;
        let prox = 1.0 - (dist / (max_w + 1.0)).clamp(0.0, 0.9);
        let sentence_bonus = if ev.same_sentence { 0.25 } else { 0.0 };
        let score = (prox * 0.75 + sentence_bonus).clamp(0.05, 1.0);

        let replace = match &best {
            None => true,
            Some((best_score, _)) => score > *best_score,
        };
        if replace {
            best = Some((
                score,
                BridgeEdge {
                    from: from_label.to_string(),
                    to: to_label.to_string(),
                    snippet,
                    paper: PaperSummary::from(paper),
                },
            ));
        }
    }
    best
}

fn edge_dedup_key(edge: &BridgeEdge) -> String {
    let pid = edge
        .paper
        .doi
        .as_deref()
        .map(|d| d.to_lowercase())
        .or_else(|| edge.paper.id.clone())
        .unwrap_or_else(|| papers::normalized_title(&edge.paper.title));
    format!(
        "{}->{}@{pid}",
        edge.from.to_lowercase(),
        edge.to.to_lowercase()
    )
}

fn path_dedup_key(path: &BridgePath) -> String {
    path.edges
        .iter()
        .map(edge_dedup_key)
        .collect::<Vec<_>>()
        .join("|")
}

/// Find 1-hop bridge paths (`X -> B -> Y`) purely in Rust from X and Y pools.
pub fn find_1hop_bridges(
    x_label: &str,
    x_terms: &[String],
    y_label: &str,
    y_terms: &[String],
    x_pool: &[Paper],
    y_pool: &[Paper],
    manual_bridge: Option<&str>,
    window_tokens: usize,
) -> Vec<BridgePath> {
    let mut excluded = Vec::new();
    excluded.extend_from_slice(x_terms);
    excluded.extend_from_slice(y_terms);

    let x_df = extract_candidate_terms(x_pool, &excluded);
    let y_df = extract_candidate_terms(y_pool, &excluded);

    // Intersection candidates ranked by min(df_x, df_y) bottleneck frequency.
    let mut candidates: Vec<(String, usize)> = x_df
        .iter()
        .filter_map(|(term, &cx)| {
            y_df.get(term).map(|&cy| {
                // Slightly prefer multi-word phrases over single generic words.
                let phrase_bonus = if term.contains(' ') { 1 } else { 0 };
                (term.clone(), cx.min(cy) * 2 + phrase_bonus)
            })
        })
        .collect();
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut ordered_terms: Vec<String> = Vec::new();
    if let Some(manual) = manual_bridge.map(str::trim).filter(|s| !s.is_empty()) {
        ordered_terms.push(manual.to_string());
    }
    for (term, _) in candidates {
        if ordered_terms.len() >= MAX_BRIDGE_CANDIDATES {
            break;
        }
        if !ordered_terms
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&term))
        {
            ordered_terms.push(term);
        }
    }

    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut paths: Vec<BridgePath> = Vec::new();

    for b_label in ordered_terms {
        let b_terms = vec![b_label.clone()];
        let Some((sx, ex)) =
            best_verified_edge(x_pool, x_label, x_terms, &b_label, &b_terms, window_tokens)
        else {
            continue;
        };
        let Some((sy, ey)) =
            best_verified_edge(y_pool, &b_label, &b_terms, y_label, y_terms, window_tokens)
        else {
            continue;
        };
        // Bottleneck score: min(score_x_to_b, score_b_to_y).
        let score = sx.min(sy);
        let Some(path) = BridgePath::new(1, vec![ex, ey], score) else {
            continue;
        };
        let key = path_dedup_key(&path);
        if seen_paths.insert(key) {
            paths.push(path);
        }
    }

    paths.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    paths
}

/// Find 2-hop bridge paths (`X -> B1 -> B2 -> Y`) purely in Rust using top
/// candidates `B1` from X, top candidates `B2` from Y, and a connector pool.
pub fn find_2hop_bridges(
    x_label: &str,
    x_terms: &[String],
    y_label: &str,
    y_terms: &[String],
    x_pool: &[Paper],
    y_pool: &[Paper],
    connector_pool: &[Paper],
    window_tokens: usize,
) -> Vec<BridgePath> {
    if connector_pool.is_empty() {
        return Vec::new();
    }
    let mut excluded = Vec::new();
    excluded.extend_from_slice(x_terms);
    excluded.extend_from_slice(y_terms);

    let top_terms = |pool: &[Paper]| -> Vec<String> {
        let df = extract_candidate_terms(pool, &excluded);
        let mut items: Vec<(String, usize)> = df.into_iter().collect();
        items.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.contains(' ').cmp(&b.0.contains(' ')))
                .then_with(|| b.0.len().cmp(&a.0.len()))
                .then_with(|| a.0.cmp(&b.0))
        });
        items
            .into_iter()
            .take(TOP_2HOP_PER_SIDE)
            .map(|(t, _)| t)
            .collect()
    };

    let b1_list = top_terms(x_pool);
    let b2_list = top_terms(y_pool);

    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut paths: Vec<BridgePath> = Vec::new();

    'outer: for b1 in &b1_list {
        let b1_terms = vec![b1.clone()];
        let Some((s_xb1, e_xb1)) =
            best_verified_edge(x_pool, x_label, x_terms, b1, &b1_terms, window_tokens)
        else {
            continue;
        };
        for b2 in &b2_list {
            if b1.eq_ignore_ascii_case(b2) {
                continue;
            }
            let b2_terms = vec![b2.clone()];
            let Some((s_b1b2, e_b1b2)) =
                best_verified_edge(connector_pool, b1, &b1_terms, b2, &b2_terms, window_tokens)
            else {
                continue;
            };
            let Some((s_b2y, e_b2y)) =
                best_verified_edge(y_pool, b2, &b2_terms, y_label, y_terms, window_tokens)
            else {
                continue;
            };
            // Bottleneck score across all 3 edges.
            let score = s_xb1.min(s_b1b2).min(s_b2y);
            let Some(path) = BridgePath::new(2, vec![e_xb1.clone(), e_b1b2, e_b2y], score) else {
                continue;
            };
            let key = path_dedup_key(&path);
            if seen_paths.insert(key) {
                paths.push(path);
                if paths.len() >= MAX_BRIDGE_CANDIDATES {
                    break 'outer;
                }
            }
        }
    }

    paths.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    paths
}

fn concept_pool_queries(concept: &str, aliases: &[String]) -> Vec<String> {
    let primary = concept.trim();
    if primary.is_empty() {
        return Vec::new();
    }
    let mut queries = vec![primary.to_string()];
    if let Some(alias) = query::best_english_alias(aliases) {
        let alias = alias.split_whitespace().collect::<Vec<_>>().join(" ");
        if !alias.is_empty() && !alias.eq_ignore_ascii_case(primary) {
            queries.push(alias);
        }
    }
    queries
}

async fn fetch_single_concept_pool(
    state: &AppState,
    concept: &str,
    aliases: &[String],
    category: Option<&str>,
    use_cache: bool,
) -> Vec<Paper> {
    let queries = concept_pool_queries(concept, aliases);
    if queries.is_empty() {
        return Vec::new();
    }
    let collected: Vec<Vec<Paper>> = stream::iter(BRIDGE_POOL_SOURCES.iter().copied())
        .map(|source| {
            let state = state.clone();
            let queries = queries.clone();
            let cat = category.map(str::to_string);
            async move {
                if !state.source_runtime.enabled(source) {
                    return Vec::new();
                }
                let mut found = Vec::new();
                for q in queries {
                    if let Ok(mut papers) = search::search_source_cached_with_limit(
                        &state,
                        source,
                        &q,
                        cat.as_deref(),
                        BRIDGE_FETCH_LIMIT,
                        use_cache,
                    )
                    .await
                    {
                        found.append(&mut papers);
                    }
                }
                found
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;

    let flat: Vec<Paper> = collected.into_iter().flatten().collect();
    papers::dedupe_papers(flat)
}

/// Orchestrate live bridge discovery (max 2 hops) using existing cached source
/// helpers. Conserves rate limits by querying X and Y pools once each.
pub async fn discover_bridges(
    state: &AppState,
    job_id: Option<&str>,
    request: &RelationRequest,
    x_terms: &[String],
    y_terms: &[String],
    window_tokens: usize,
) -> Result<Vec<BridgePath>, AppError> {
    if let Some(job_id) = job_id {
        let _ = store::update_job(
            &state.db,
            job_id,
            JobStatus::Running,
            "mencari kandidat jembatan tidak langsung (maks. 2 hop)",
        )
        .await;
    }

    let category = request
        .filters
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let use_cache = !request.rerun;

    let x_pool =
        fetch_single_concept_pool(state, &request.x, &request.aliases_x, category, use_cache).await;
    let y_pool =
        fetch_single_concept_pool(state, &request.y, &request.aliases_y, category, use_cache).await;

    let mut paths = find_1hop_bridges(
        &request.x,
        x_terms,
        &request.y,
        y_terms,
        &x_pool,
        &y_pool,
        request.manual_bridge.as_deref(),
        window_tokens,
    );

    // Run 2-hop only when 1-hop results are empty or sparse (< 3).
    if paths.len() < 3 {
        let mut connector_pool = Vec::new();
        connector_pool.extend(x_pool.iter().cloned());
        connector_pool.extend(y_pool.iter().cloned());

        // Also pull local OAI-PMH records matching top X/Y candidate terms if available.
        let mut excluded = Vec::new();
        excluded.extend_from_slice(x_terms);
        excluded.extend_from_slice(y_terms);
        let x_df = extract_candidate_terms(&x_pool, &excluded);
        let y_df = extract_candidate_terms(&y_pool, &excluded);
        let mut x_top: Vec<(String, usize)> = x_df.into_iter().collect();
        let mut y_top: Vec<(String, usize)> = y_df.into_iter().collect();
        x_top.sort_by(|a, b| b.1.cmp(&a.1));
        y_top.sort_by(|a, b| b.1.cmp(&a.1));

        for (b1, _) in x_top.iter().take(2) {
            if let Ok(local_hits) = crate::oai_pmh::search_local_records(
                &state.db,
                crate::oai_pmh::JURNAL_BSI_OAI_URL,
                b1,
                Source::JurnalBsi,
                15,
            )
            .await
            {
                connector_pool.extend(local_hits);
            }
        }
        for (b2, _) in y_top.iter().take(2) {
            if let Ok(local_hits) = crate::oai_pmh::search_local_records(
                &state.db,
                crate::oai_pmh::JURNAL_BSI_OAI_URL,
                b2,
                Source::JurnalBsi,
                15,
            )
            .await
            {
                connector_pool.extend(local_hits);
            }
        }
        let connector_pool = papers::dedupe_papers(connector_pool);

        let two_hop = find_2hop_bridges(
            &request.x,
            x_terms,
            &request.y,
            y_terms,
            &x_pool,
            &y_pool,
            &connector_pool,
            window_tokens,
        );
        paths.extend(two_hop);
    }

    paths.truncate(MAX_BRIDGE_CANDIDATES);

    // Ensure every paper referenced by a bridge edge exists in SQLite so
    // "Simpan Rantai ke Koleksi" works immediately without re-fetching.
    let needed_ids: HashSet<String> = paths
        .iter()
        .flat_map(|bp| bp.edges.iter())
        .filter_map(|e| e.paper.id.clone())
        .collect();
    if !needed_ids.is_empty() {
        let mut to_persist: Vec<Paper> = Vec::new();
        let mut seen_persist: HashSet<String> = HashSet::new();
        for p in x_pool.iter().chain(y_pool.iter()) {
            if let Some(id) = p.id.as_ref()
                && needed_ids.contains(id)
                && seen_persist.insert(id.clone())
            {
                to_persist.push(p.clone());
            }
        }
        if !to_persist.is_empty()
            && let Err(err) = store::upsert_papers(&state.db, &to_persist).await
        {
            tracing::warn!(error = %err, "gagal menyimpan paper jembatan ke database lokal");
        }
    }

    // Ensure terms helper stays referenced if needed later.
    let _ = query::DEFAULT_PROVIDER_PROXIMITY;
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_pool_queries_keep_primary_and_add_best_english_alias() {
        let aliases = vec!["kecemasan".to_string(), "anxiety".to_string()];
        assert_eq!(
            concept_pool_queries(" kecemasan ", &aliases),
            vec!["kecemasan".to_string(), "anxiety".to_string()]
        );
        assert_eq!(concept_pool_queries("anxiety", &aliases), vec!["anxiety".to_string()]);
        assert!(concept_pool_queries("  ", &aliases).is_empty());
    }

    fn paper(id: &str, title: &str, abstract_text: &str) -> Paper {
        Paper {
            id: Some(id.to_string()),
            title: title.to_string(),
            abstract_text: Some(abstract_text.to_string()),
            source: Source::OpenAlex,
            ..Paper::default()
        }
    }

    #[test]
    fn finds_1hop_bridge_and_filters_stopwords_and_hubs() {
        let x_terms = vec!["tempe".to_string()];
        let y_terms = vec!["depression".to_string()];
        let x_pool = vec![paper(
            "p1",
            "Tempe study in Indonesia",
            "Fermented tempe increases isoflavone bioavailability in this method and result analysis.",
        )];
        let y_pool = vec![paper(
            "p2",
            "Isoflavone and depression",
            "Dietary isoflavone intake reduces depression symptoms in adults. Study method result Indonesia.",
        )];

        // Verify stopwords & generic hubs are filtered out.
        let extracted = extract_candidate_terms(&x_pool, &["tempe".to_string()]);
        assert!(!extracted.contains_key("study"));
        assert!(!extracted.contains_key("result"));
        assert!(!extracted.contains_key("method"));
        assert!(!extracted.contains_key("indonesia"));
        assert!(!extracted.contains_key("analysis"));
        assert!(extracted.contains_key("isoflavone"));

        let bridges = find_1hop_bridges(
            "tempe",
            &x_terms,
            "depression",
            &y_terms,
            &x_pool,
            &y_pool,
            None,
            50,
        );
        assert!(!bridges.is_empty(), "expected 1-hop bridge via isoflavone");
        let first = &bridges[0];
        assert_eq!(first.hop_count, 1);
        assert_eq!(first.status, BRIDGE_STATUS);
        assert_eq!(first.status_label, BRIDGE_STATUS_LABEL);
        assert_eq!(first.edges.len(), 2);
        assert!(first.edges[0].from.eq_ignore_ascii_case("tempe"));
        assert!(first.edges[0].to.eq_ignore_ascii_case("isoflavone"));
        assert!(first.edges[1].from.eq_ignore_ascii_case("isoflavone"));
        assert!(first.edges[1].to.eq_ignore_ascii_case("depression"));
        assert!(!first.edges[0].snippet.is_empty());
        assert!(!first.edges[1].snippet.is_empty());
    }

    #[test]
    fn finds_2hop_bridge_and_enforces_max_hop_limit() {
        let x_terms = vec!["tempe".to_string()];
        let y_terms = vec!["mood".to_string()];

        let x_pool = vec![paper(
            "px",
            "Tempe nutrition",
            "Daily tempe consumption boosts tryptophan levels.",
        )];
        let y_pool = vec![paper(
            "py",
            "Serotonin regulation",
            "Brain serotonin signaling stabilizes mood balance.",
        )];
        let connector_pool = vec![paper(
            "pc",
            "Amino acid pathway",
            "Plasma tryptophan is the precursor for serotonin synthesis.",
        )];

        let paths = find_2hop_bridges(
            "tempe",
            &x_terms,
            "mood",
            &y_terms,
            &x_pool,
            &y_pool,
            &connector_pool,
            50,
        );
        assert!(
            !paths.is_empty(),
            "expected 2-hop bridge tempe->tryptophan->serotonin->mood"
        );
        let path = &paths[0];
        assert_eq!(path.hop_count, 2);
        assert!(path.hop_count <= MAX_HOP_COUNT);
        assert_eq!(path.status, BRIDGE_STATUS);
        assert_eq!(path.edges.len(), 3);
        assert!(path.edges.iter().all(|e| !e.snippet.is_empty()));

        // Enforce hard cap: hop_count > 2 must be rejected.
        assert!(BridgePath::new(3, path.edges.clone(), 0.5).is_none());
        assert!(BridgePath::new(0, path.edges.clone(), 0.5).is_none());
    }
}

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::{HashMap, HashSet};

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::AppState;
use crate::collections;
use crate::errors::AppError;
use crate::llm::{ChatMessage, parse_json_value};
use crate::models::{Chunk, JobStatus, Paper};
use crate::prompts::{COMPARISON_SYSTEM, fill_comparison_prompt};
use crate::store;
use crate::vector::{InMemoryVectorStore, VectorRecord, VectorStore};

const MIN_PAPERS: usize = 2;
const MAX_PAPERS: usize = 8;
const MAX_CHUNKS_PER_PAPER: usize = 5;
const EXTRACTION_CONCURRENCY: usize = 3;
const NO_EVIDENCE_CELL: &str = "tidak disebutkan";
const DEFAULT_COMPARE_QUERY: &str = "metode, data, hasil, dan keterbatasan penelitian";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompareRequest {
    #[serde(default)]
    pub paper_ids: Vec<String>,
    #[serde(default)]
    pub question: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldCell {
    pub nilai: String,
    pub halaman: Vec<i32>,
    /// Author-year citation label rendered next to the extracted value.
    #[serde(default)]
    pub sitasi: String,
}

impl FieldCell {
    fn none() -> Self {
        Self {
            nilai: NO_EVIDENCE_CELL.to_string(),
            halaman: Vec::new(),
            sitasi: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComparisonRow {
    pub paper: Paper,
    pub metode: FieldCell,
    pub data: FieldCell,
    pub hasil: FieldCell,
    pub keterbatasan: FieldCell,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompareResponse {
    pub collection_id: String,
    pub rows: Vec<ComparisonRow>,
    pub warnings: Vec<String>,
    pub csv: String,
    pub markdown: String,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn no_evidence_row(paper: Paper) -> ComparisonRow {
    ComparisonRow {
        paper,
        metode: FieldCell::none(),
        data: FieldCell::none(),
        hasil: FieldCell::none(),
        keterbatasan: FieldCell::none(),
    }
}

fn normalize_cell(raw: &str, raw_pages: &[i32], allowed_pages: &HashSet<i32>) -> FieldCell {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.eq_ignore_ascii_case(NO_EVIDENCE_CELL) {
        return FieldCell::none();
    }
    let mut pages: Vec<i32> = raw_pages
        .iter()
        .copied()
        .filter(|page| allowed_pages.contains(page))
        .collect();
    pages.sort_unstable();
    pages.dedup();
    FieldCell {
        nilai: text,
        halaman: pages,
        sitasi: String::new(),
    }
}

fn parse_pages(value: Option<&Value>) -> Vec<i32> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_i64()
                        .and_then(|number| i32::try_from(number).ok())
                        .or_else(|| item.as_str().and_then(|text| text.trim().parse::<i32>().ok()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse one field cell from the model's JSON. Accepts the documented object
/// form, a plain string, or a missing value (treated as no evidence).
fn parse_field(
    value: Option<&Value>,
    allowed_pages: &HashSet<i32>,
    paper: &Paper,
    is_abstract: bool,
) -> FieldCell {
    let mut cell = match value {
        Some(Value::String(text)) => normalize_cell(text, &[], allowed_pages),
        Some(Value::Object(map)) => {
            let text = map
                .get("nilai")
                .or_else(|| map.get("value"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let pages = parse_pages(map.get("halaman").or_else(|| map.get("pages")));
            normalize_cell(text, &pages, allowed_pages)
        }
        _ => FieldCell::none(),
    };
    if is_abstract {
        cell.halaman.clear();
    }
    if cell.nilai != NO_EVIDENCE_CELL {
        cell.sitasi = paper.citation_label_pages(&cell.halaman, is_abstract);
    }
    cell
}

fn parse_row(
    value: &Value,
    paper: Paper,
    allowed_pages: &HashSet<i32>,
    is_abstract: bool,
) -> ComparisonRow {
    let metode = parse_field(value.get("metode"), allowed_pages, &paper, is_abstract);
    let data = parse_field(value.get("data"), allowed_pages, &paper, is_abstract);
    let hasil = parse_field(value.get("hasil"), allowed_pages, &paper, is_abstract);
    let keterbatasan =
        parse_field(value.get("keterbatasan"), allowed_pages, &paper, is_abstract);
    ComparisonRow {
        paper,
        metode,
        data,
        hasil,
        keterbatasan,
    }
}

async fn progress(state: &AppState, job_id: &str, message: &str) {
    if let Err(err) = store::update_job(&state.db, job_id, JobStatus::Running, message).await {
        tracing::warn!(job_id, error = %err, "gagal memperbarui progres job perbandingan");
    }
}

/// Validate that 2-8 unique papers belong to the collection, preserving the
/// requested order.
pub async fn validate_selection(
    pool: &sqlx::SqlitePool,
    collection_id: &str,
    paper_ids: &[String],
) -> Result<Vec<Paper>, AppError> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut ordered: Vec<String> = Vec::new();
    for raw in paper_ids {
        let id = raw.trim();
        if id.is_empty() {
            continue;
        }
        if !seen.insert(id.to_string()) {
            return Err(AppError::BadRequest(
                "paper yang dipilih tidak boleh duplikat".to_string(),
            ));
        }
        ordered.push(id.to_string());
    }
    if ordered.len() < MIN_PAPERS || ordered.len() > MAX_PAPERS {
        return Err(AppError::BadRequest(
            "pilih 2 sampai 8 paper dari koleksi ini".to_string(),
        ));
    }
    let collection_papers = collections::list_collection_papers(pool, collection_id).await?;
    let by_id: HashMap<String, Paper> = collection_papers
        .into_iter()
        .filter_map(|paper| paper.id.clone().map(|id| (id, paper)))
        .collect();
    let mut selected = Vec::with_capacity(ordered.len());
    for id in ordered {
        let paper = by_id.get(&id).cloned().ok_or_else(|| {
            AppError::BadRequest(format!("paper {id} tidak ada di koleksi ini"))
        })?;
        selected.push(paper);
    }
    Ok(selected)
}

async fn select_chunks(
    state: &AppState,
    paper_id: &str,
    query_vector: &[f32],
    model: &str,
) -> Result<Vec<Chunk>, AppError> {
    let stored = store::load_chunks_with_vectors(
        &state.db,
        &[paper_id.to_string()],
        model,
    )
    .await?;
    let stored: Vec<_> = stored
        .into_iter()
        .filter(|item| item.vector.len() == query_vector.len())
        .collect();
    if stored.is_empty() {
        return Ok(Vec::new());
    }
    let records: Vec<VectorRecord> = stored
        .iter()
        .map(|item| VectorRecord {
            chunk_id: item.chunk.id,
            paper_id: item.chunk.paper_id.clone(),
            vector: item.vector.clone(),
        })
        .collect();
    let mut vector_store = InMemoryVectorStore::default();
    vector_store.add(records);
    let allowed: HashSet<String> = [paper_id.to_string()].into_iter().collect();
    let hits = vector_store.search(query_vector, Some(&allowed), MAX_CHUNKS_PER_PAPER);
    let chunks_by_id: HashMap<i64, Chunk> = stored
        .into_iter()
        .map(|item| (item.chunk.id, item.chunk))
        .collect();
    Ok(hits
        .into_iter()
        .filter_map(|hit| chunks_by_id.get(&hit.chunk_id).cloned())
        .collect())
}

fn format_chunks(chunks: &[Chunk]) -> String {
    let mut text = String::new();
    for chunk in chunks {
        if chunk.is_abstract {
            text.push_str(&format!(
                "[Abstrak; potongan {}]\n{}\n\n",
                chunk.chunk_index, chunk.text
            ));
        } else {
            let page = chunk
                .page
                .map(|page| page.to_string())
                .unwrap_or_else(|| "-".to_string());
            text.push_str(&format!(
                "[Halaman {page}; potongan {}]\n{}\n\n",
                chunk.chunk_index, chunk.text
            ));
        }
    }
    text
}

async fn extract_fields(
    state: &AppState,
    paper: &Paper,
    chunks: &[Chunk],
) -> Result<ComparisonRow, AppError> {
    if chunks.is_empty() {
        return Ok(no_evidence_row(paper.clone()));
    }
    let allowed_pages: HashSet<i32> = chunks.iter().filter_map(|chunk| chunk.page).collect();
    let is_abstract = chunks.iter().all(|chunk| chunk.is_abstract);
    let prompt = fill_comparison_prompt(&paper.title, &format_chunks(chunks));
    let messages = vec![
        ChatMessage::system(COMPARISON_SYSTEM),
        ChatMessage::user(prompt),
    ];
    let raw = state.llm.chat(&messages).await?;
    let value = parse_json_value(&raw)?;
    Ok(parse_row(&value, paper.clone(), &allowed_pages, is_abstract))
}

pub fn cell_display(cell: &FieldCell) -> String {
    if cell.sitasi.is_empty() {
        cell.nilai.clone()
    } else {
        format!("{} {}", cell.nilai, cell.sitasi)
    }
}

fn csv_escape(value: &str) -> String {
    let needs_quotes = value.contains(',')
        || value.contains('"')
        || value.contains('\n')
        || value.contains('\r');
    if needs_quotes {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub fn render_csv(rows: &[ComparisonRow]) -> String {
    let mut out = String::from("Paper,Metode,Data,Hasil,Keterbatasan\n");
    for row in rows {
        let cells = [
            row.paper.title.clone(),
            cell_display(&row.metode),
            cell_display(&row.data),
            cell_display(&row.hasil),
            cell_display(&row.keterbatasan),
        ];
        out.push_str(
            &cells
                .iter()
                .map(|cell| csv_escape(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

fn md_escape(value: &str) -> String {
    value.replace('|', "\\|").replace(['\n', '\r'], " ")
}

pub fn render_markdown(rows: &[ComparisonRow]) -> String {
    let mut out = String::from(
        "| Paper | Metode | Data | Hasil | Keterbatasan |\n| --- | --- | --- | --- | --- |\n",
    );
    for row in rows {
        let cells = [
            row.paper.title.clone(),
            cell_display(&row.metode),
            cell_display(&row.data),
            cell_display(&row.hasil),
            cell_display(&row.keterbatasan),
        ];
        out.push('|');
        for cell in cells {
            out.push(' ');
            out.push_str(&md_escape(&cell));
            out.push_str(" |");
        }
        out.push('\n');
    }
    out
}

async fn run_compare_inner(
    state: &AppState,
    job_id: &str,
    collection_id: &str,
    request: &CompareRequest,
) -> Result<CompareResponse, AppError> {
    let papers = validate_selection(&state.db, collection_id, &request.paper_ids).await?;
    let query = request
        .question
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_COMPARE_QUERY);
    progress(state, job_id, "mengambil kutipan yang relevan dari tiap paper").await;
    let (query_vector, embed_model) = state.embed.embed_one_with_model(query).await?;
    let paper_count = papers.len();
    let mut prepared: Vec<(Paper, Vec<Chunk>)> = Vec::with_capacity(paper_count);
    for (index, paper) in papers.into_iter().enumerate() {
        let paper_id = paper
            .id
            .clone()
            .ok_or_else(|| AppError::Internal("paper tanpa id dalam perbandingan".to_string()))?;
        let chunks = select_chunks(state, &paper_id, &query_vector, &embed_model).await?;
        prepared.push((paper, chunks));
        progress(
            state,
            job_id,
            &format!("mengambil kutipan {} dari {} paper", index + 1, paper_count),
        )
        .await;
    }

    let total = prepared.len();
    progress(state, job_id, "mengekstrak metode, data, hasil, dan keterbatasan").await;
    let worker_state = state.clone();
    let results: Vec<(usize, Paper, Result<ComparisonRow, AppError>)> = stream::iter(
        prepared.into_iter().enumerate(),
    )
    .map(|(index, (paper, chunks))| {
        let state = worker_state.clone();
        async move {
            let result = extract_fields(&state, &paper, &chunks).await;
            (index, paper, result)
        }
    })
    .buffer_unordered(EXTRACTION_CONCURRENCY)
    .collect()
    .await;
    let mut results = results;
    results.sort_by_key(|(index, _, _)| *index);

    let mut rows: Vec<ComparisonRow> = Vec::with_capacity(total);
    let mut warnings: Vec<String> = Vec::new();
    let mut failures = 0usize;
    for (_, paper, result) in results {
        match result {
            Ok(row) => rows.push(row),
            Err(err) => {
                failures += 1;
                warnings.push(format!(
                    "gagal mengekstrak \"{}\": {err}",
                    truncate_chars(&paper.title, 80)
                ));
                rows.push(no_evidence_row(paper));
            }
        }
    }
    if failures == total && total > 0 {
        return Err(AppError::External(format!(
            "semua paper gagal diekstrak: {}",
            warnings.join("; ")
        )));
    }
    let csv = render_csv(&rows);
    let markdown = render_markdown(&rows);
    Ok(CompareResponse {
        collection_id: collection_id.to_string(),
        rows,
        warnings,
        csv,
        markdown,
    })
}

/// Run the comparison job and store its result or error in MySQL.
pub async fn run_compare_job(
    state: AppState,
    job_id: String,
    collection_id: String,
    request: CompareRequest,
) {
    match run_compare_inner(&state, &job_id, &collection_id, &request).await {
        Ok(response) => match serde_json::to_string(&response) {
            Ok(result_json) => {
                if let Err(err) =
                    store::finish_job(&state.db, &job_id, "selesai", &result_json).await
                {
                    tracing::error!(job_id, error = %err, "gagal menyimpan hasil job perbandingan");
                }
            }
            Err(err) => {
                if let Err(db_err) = store::fail_job(
                    &state.db,
                    &job_id,
                    "gagal",
                    &format!("gagal serialisasi hasil perbandingan: {err}"),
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
    use crate::models::Source;

    fn row_with(paper: &str, title: &str) -> ComparisonRow {
        ComparisonRow {
            paper: Paper {
                id: Some(paper.to_string()),
                title: title.to_string(),
                year: Some(2024),
                authors: vec!["Ana".to_string()],
                source: Source::OpenAlex,
                ..Paper::default()
            },
            metode: FieldCell {
                nilai: "RCT".to_string(),
                halaman: vec![2],
                sitasi: "[Ana, 2024, hlm. 2]".to_string(),
            },
            data: FieldCell::none(),
            hasil: FieldCell {
                nilai: "Skor naik".to_string(),
                halaman: vec![3, 4],
                sitasi: "[Ana, 2024, hlm. 3, 4]".to_string(),
            },
            keterbatasan: FieldCell::none(),
        }
    }

    #[test]
    fn field_parsing_filters_unknown_pages_and_defaults_to_no_evidence() {
        let allowed: HashSet<i32> = [1, 3].into_iter().collect();
        let value = serde_json::json!({
            "metode": {"nilai": "Survei", "halaman": [1, 9, 1]},
            "data": {"nilai": "tidak disebutkan", "halaman": [1]},
            "hasil": "Akurasi 90%",
            "keterbatasan": {"nilai": "  ", "halaman": []}
        });
        let row = parse_row(&value, Paper::default(), &allowed, false);
        assert_eq!(row.metode.nilai, "Survei");
        assert_eq!(row.metode.halaman, vec![1]);
        assert_eq!(row.metode.sitasi, "[Anonim, tanpa tahun, hlm. 1]");
        assert_eq!(row.data, FieldCell::none());
        assert_eq!(row.hasil.nilai, "Akurasi 90%");
        assert!(row.hasil.halaman.is_empty());
        assert_eq!(row.hasil.sitasi, "[Anonim, tanpa tahun]");
        assert_eq!(row.keterbatasan, FieldCell::none());
    }

    #[test]
    fn abstract_only_paper_gets_abstrak_citation_without_pages() {
        let paper = Paper {
            title: "Paper abstrak".to_string(),
            authors: vec!["Ana".to_string()],
            year: Some(2024),
            source: Source::OpenAlex,
            ..Paper::default()
        };
        let allowed: HashSet<i32> = [0].into_iter().collect();
        let value = serde_json::json!({
            "metode": {"nilai": "Survei", "halaman": [0]},
            "data": "Data abstrak",
            "hasil": "tidak disebutkan",
            "keterbatasan": {"nilai": "Sampel kecil", "halaman": []}
        });
        let row = parse_row(&value, paper, &allowed, true);
        assert_eq!(row.metode.halaman, Vec::<i32>::new());
        assert_eq!(row.metode.sitasi, "[Ana, 2024, Abstrak]");
        assert_eq!(row.data.sitasi, "[Ana, 2024, Abstrak]");
        assert_eq!(row.hasil, FieldCell::none());
        assert_eq!(row.keterbatasan.sitasi, "[Ana, 2024, Abstrak]");
        assert_eq!(cell_display(&row.metode), "Survei [Ana, 2024, Abstrak]");
    }

    #[test]
    fn csv_and_markdown_render_fields_pages_and_escape() {
        let row = row_with("p1", "Judul, dengan \"kutip\" | pipa");
        let csv = render_csv(std::slice::from_ref(&row));
        assert!(csv.starts_with("Paper,Metode,Data,Hasil,Keterbatasan\n"));
        assert!(csv.contains(
            "\"Judul, dengan \"\"kutip\"\" | pipa\",\"RCT [Ana, 2024, hlm. 2]\",tidak disebutkan,\"Skor naik [Ana, 2024, hlm. 3, 4]\",tidak disebutkan"
        ));
        let markdown = render_markdown(&[row]);
        assert!(markdown.contains("| Paper | Metode | Data | Hasil | Keterbatasan |"));
        assert!(markdown.contains("Judul, dengan \"kutip\" \\| pipa"));
        assert!(markdown.contains("RCT [Ana, 2024, hlm. 2]"));
        assert!(markdown.contains("tidak disebutkan"));
    }

    #[test]
    fn empty_evidence_row_uses_tidak_disebutkan() {
        let row = no_evidence_row(Paper::default());
        assert_eq!(cell_display(&row.metode), "tidak disebutkan");
        assert_eq!(row.data.nilai, "tidak disebutkan");
    }

    async fn test_pool() -> Option<sqlx::SqlitePool> {
        crate::db::test_pool().await.ok()
    }

    struct CompareLlmResponder;

    impl wiremock::Respond for CompareLlmResponder {
        fn respond(&self, _request: &wiremock::Request) -> wiremock::ResponseTemplate {
            wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{"message": {"content": serde_json::json!({
                    "metode": {"nilai": "RCT", "halaman": [1, 9]},
                    "data": {"nilai": "Data uji", "halaman": [2]},
                    "hasil": {"nilai": "tidak disebutkan", "halaman": []},
                    "keterbatasan": "Sampel kecil"
                }).to_string()}}]
            }))
        }
    }

    struct CompareEmbedResponder;

    impl wiremock::Respond for CompareEmbedResponder {
        fn respond(&self, request: &wiremock::Request) -> wiremock::ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let count = body["input"].as_array().map(|input| input.len()).unwrap_or(0);
            let data: Vec<Value> = (0..count)
                .map(|index| serde_json::json!({"index": index, "embedding": [1.0, 0.0]}))
                .collect();
            wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": data}))
        }
    }

    #[tokio::test]
    async fn compare_job_extracts_fields_with_pages_and_exports() {
        use crate::config::Config;
        use crate::models::JobStatus;
        use crate::store::NewChunk;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer};

        let Some(pool) = test_pool().await else {
            eprintln!("tes perbandingan dilewati: DATABASE_URL belum diisi");
            return;
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(CompareLlmResponder)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/embeddings"))
            .respond_with(CompareEmbedResponder)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let config = Config::from_lookup(|key| match key {
            "LLM_BASE_URL" => Some(format!("{}/v1", server.uri())),
            "LLM_API_KEY" => Some("test-key".to_string()),
            "LLM_MODEL" => Some("test-model".to_string()),
            "EMBED_BASE_URL" => Some(format!("{}/v1", server.uri())),
            "EMBED_API_KEY" => Some("test-key".to_string()),
            "EMBED_MODEL" => Some("test-model".to_string()),
            "CONTACT_EMAIL" => Some("test@example.com".to_string()),
            "DATA_DIR" => Some(dir.path().to_string_lossy().to_string()),
            _ => None,
        });
        let state = AppState::from_config(config, pool.clone()).unwrap();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let collection = crate::collections::create_collection(
            &pool,
            &format!("Banding {suffix}"),
        )
        .await
        .unwrap();
        let paper_id = format!("banding-{suffix}");
        let paper = Paper {
            id: Some(paper_id.clone()),
            title: "Paper banding".to_string(),
            authors: vec!["Ana".to_string()],
            year: Some(2024),
            source: Source::OpenAlex,
            ..Paper::default()
        };
        let chunks = vec![
            NewChunk {
                page: Some(1),
                chunk_index: 0,
                text: "Metode eksperimen.".to_string(),
                is_abstract: false,
            },
            NewChunk {
                page: Some(2),
                chunk_index: 1,
                text: "Hasil dan data.".to_string(),
                is_abstract: false,
            },
        ];
        let vectors = vec![vec![1.0f32, 0.0], vec![0.0f32, 1.0]];
        let file_hash = format!("banding-hash-{suffix}");
        store::save_paper_chunks(
            &pool,
            &paper,
            &file_hash,
            "test-model",
            &chunks,
            &vectors,
        )
        .await
        .unwrap();
        crate::collections::add_paper(&pool, &collection.id, &paper_id)
            .await
            .unwrap();
        let invalid_job_id = store::create_job(&pool, "compare").await.unwrap();
        run_compare_job(
            state.clone(),
            invalid_job_id.clone(),
            collection.id.clone(),
            CompareRequest {
                paper_ids: vec![paper_id.clone(), paper_id.clone()],
                question: None,
            },
        )
        .await;
        let job = store::get_job(&pool, &invalid_job_id).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Failed);
        assert!(job.error.unwrap_or_default().contains("duplikat"));

        let second_id = format!("banding2-{suffix}");
        let second_paper = Paper {
            id: Some(second_id.clone()),
            title: "Paper banding dua".to_string(),
            source: Source::OpenAlex,
            ..Paper::default()
        };
        store::save_paper_chunks(
            &pool,
            &second_paper,
            &format!("banding-hash2-{suffix}"),
            "test-model",
            &chunks,
            &vectors,
        )
        .await
        .unwrap();
        crate::collections::add_paper(&pool, &collection.id, &second_id)
            .await
            .unwrap();
        let job_id = store::create_job(&pool, "compare").await.unwrap();
        run_compare_job(
            state,
            job_id.clone(),
            collection.id.clone(),
            CompareRequest {
                paper_ids: vec![paper_id.clone(), second_id.clone()],
                question: Some("metode".to_string()),
            },
        )
        .await;
        let job = store::get_job(&pool, &job_id).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Done, "job: {job:?}");
        let response: CompareResponse =
            serde_json::from_str(job.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(response.rows.len(), 2);
        assert_eq!(response.rows[0].metode.nilai, "RCT");
        assert_eq!(response.rows[0].metode.halaman, vec![1]);
        assert_eq!(
            response.rows[0].metode.sitasi,
            "[Ana, 2024, hlm. 1]"
        );
        assert_eq!(response.rows[0].data.halaman, vec![2]);
        assert_eq!(
            response.rows[0].data.sitasi,
            "[Ana, 2024, hlm. 2]"
        );
        assert_eq!(response.rows[0].hasil.nilai, "tidak disebutkan");
        assert!(response.csv.contains("Paper,Metode,Data,Hasil,Keterbatasan"));
        assert!(response.csv.contains("RCT [Ana, 2024, hlm. 1]"));
        assert!(response.markdown.contains("| Paper | Metode | Data | Hasil | Keterbatasan |"));
        assert!(response.warnings.is_empty());

        for id in [&invalid_job_id, &job_id] {
            sqlx::query("DELETE FROM jobs WHERE id = ?")
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
        }
        crate::collections::delete_collection(&pool, &collection.id)
            .await
            .unwrap();
        for id in [&paper_id, &second_id] {
            sqlx::query("DELETE FROM papers WHERE id = ?")
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
        }
        pool.close().await;
    }
}

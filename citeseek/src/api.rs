// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use axum::Json;
use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::chat::{ChatRequest, run_chat_job};
use crate::collections::{self, UploadFields};
use crate::compare::{CompareRequest, run_compare_job};
use crate::errors::AppError;
use crate::export::{self, ExportFormat};
use crate::history;
use crate::models::Paper;
use crate::search::{SearchEvent, SearchRequest, run_search_job};
use crate::sessions;
use crate::store;
use crate::workspace;

pub async fn start_search(
    State(state): State<AppState>,
    Json(request): Json<SearchRequest>,
) -> Result<Json<Value>, AppError> {
    if request.question.trim().is_empty() {
        return Err(AppError::BadRequest(
            "pertanyaan tidak boleh kosong".to_string(),
        ));
    }
    let job_id = store::create_job(&state.db, "search").await?;
    let worker_state = state.clone();
    let worker_job_id = job_id.clone();
    tokio::spawn(async move {
        run_search_job(worker_state, worker_job_id, request).await;
    });
    Ok(Json(json!({ "job_id": job_id })))
}

/// Progressive search over Server-Sent Events. The SSE stream is POSTed to
/// because the question/filters are a JSON body. Events are emitted as
/// `event: <name>` + `data: <json>`; the final event carries the session id.
pub async fn start_search_stream(
    State(state): State<AppState>,
    Json(request): Json<SearchRequest>,
) -> Result<Response, AppError> {
    if request.question.trim().is_empty() {
        return Err(AppError::BadRequest(
            "pertanyaan tidak boleh kosong".to_string(),
        ));
    }
    let filters_json = serde_json::to_string(&request.filters).ok();
    let session_id = sessions::create_session(
        &state.db,
        "search",
        &request.question,
        None,
        filters_json.as_deref(),
        Some(&state.config.llm_model),
        Some(&state.config.embed_model),
    )
    .await?;
    let (sender, receiver) = tokio::sync::mpsc::channel::<SearchEvent>(64);
    let worker_state = state.clone();
    let worker_session_id = session_id.clone();
    tokio::spawn(async move {
        crate::search::run_search_stream_job(worker_state, worker_session_id, request, sender)
            .await;
    });
    let stream = futures::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|event| {
            let name = event.event_name();
            let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
            let payload = format!("event: {name}\ndata: {data}\n\n");
            (
                Ok::<_, std::io::Error>(axum::body::Bytes::from(payload)),
                receiver,
            )
        })
    });
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    Ok((StatusCode::OK, headers, Body::from_stream(stream)).into_response())
}

pub async fn get_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let job = store::get_job(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id} tidak ditemukan")))?;
    let result: Option<Value> = job
        .result_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());
    Ok(Json(json!({
        "id": job.id,
        "kind": job.kind,
        "status": job.status,
        "message": job.message,
        "error": job.error,
        "result": result,
        "created_at": job.created_at,
        "updated_at": job.updated_at,
    })))
}

pub async fn get_workspace_settings(
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let root = workspace::current_root(
        &state.db,
        std::path::Path::new(&state.config.workspace_root),
    )
    .await?;
    Ok(Json(json!({
        "workspace_root": root.to_string_lossy(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct WorkspaceSettingsRequest {
    pub workspace_root: String,
}

pub async fn update_workspace_settings(
    State(state): State<AppState>,
    Json(request): Json<WorkspaceSettingsRequest>,
) -> Result<Json<Value>, AppError> {
    let root = workspace::save_root(&state.db, &request.workspace_root).await?;
    Ok(Json(json!({
        "workspace_root": root.to_string_lossy(),
    })))
}

pub async fn list_collections(
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let collections = collections::list_collections(&state.db).await?;
    Ok(Json(json!({ "collections": collections })))
}

#[derive(Debug, Deserialize)]
pub struct NameRequest {
    pub name: String,
}

pub async fn create_collection(
    State(state): State<AppState>,
    Json(request): Json<NameRequest>,
) -> Result<Json<Value>, AppError> {
    let collection = collections::create_collection(&state.db, &request.name).await?;
    Ok(Json(json!({ "collection": collection })))
}

pub async fn rename_collection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<NameRequest>,
) -> Result<Json<Value>, AppError> {
    let collection = collections::rename_collection(&state.db, &id, &request.name).await?;
    Ok(Json(json!({ "collection": collection })))
}

pub async fn delete_collection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    collections::delete_collection(&state.db, &id).await?;
    Ok(Json(json!({ "deleted": true })))
}

pub async fn list_collection_papers(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let papers = collections::list_collection_papers(&state.db, &id).await?;
    Ok(Json(json!({ "papers": papers })))
}

pub async fn save_paper(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(paper): Json<Paper>,
) -> Result<Json<Value>, AppError> {
    let paper = collections::save_paper_to_collection(&state, &id, paper).await?;
    Ok(Json(json!({ "paper": paper })))
}

pub async fn remove_paper(
    State(state): State<AppState>,
    Path((id, paper_id)): Path<(String, String)>,
) -> Result<Json<Value>, AppError> {
    collections::remove_paper(&state.db, &id, &paper_id).await?;
    Ok(Json(json!({ "removed": true })))
}

fn parse_authors(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(authors) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return authors
            .into_iter()
            .map(|author| author.trim().to_string())
            .filter(|author| !author.is_empty())
            .collect();
    }
    trimmed
        .split([',', ';'])
        .map(|author| author.trim().to_string())
        .filter(|author| !author.is_empty())
        .collect()
}

pub async fn upload_paper(
    State(state): State<AppState>,
    Path(collection_id): Path<String>,
    mut multipart: Multipart,
) -> Result<Json<Value>, AppError> {
    let mut fields = UploadFields::default();
    let mut file_bytes: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| AppError::BadRequest(format!("form unggah tidak valid: {err}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "file" => {
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("file unggahan tidak valid: {err}")))?;
                file_bytes = Some(bytes.to_vec());
            }
            "paper" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("field {name} tidak valid: {err}")))?;
                if !value.trim().is_empty() {
                    fields.paper = Some(serde_json::from_str(&value).map_err(|err| {
                        AppError::BadRequest(format!("metadata paper tidak valid: {err}"))
                    })?);
                }
            }
            "doi" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("field {name} tidak valid: {err}")))?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    fields.doi = Some(value);
                }
            }
            "title" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("field {name} tidak valid: {err}")))?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    fields.title = Some(value);
                }
            }
            "authors" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("field {name} tidak valid: {err}")))?;
                let authors = parse_authors(&value);
                if !authors.is_empty() {
                    fields.authors = Some(authors);
                }
            }
            "year" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("field {name} tidak valid: {err}")))?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    let year = value.parse::<i32>().map_err(|_| {
                        AppError::BadRequest("tahun harus berupa angka".to_string())
                    })?;
                    fields.year = Some(year);
                }
            }
            "journal" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| AppError::BadRequest(format!("field {name} tidak valid: {err}")))?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    fields.journal = Some(value);
                }
            }
            _ => {}
        }
    }
    let bytes = file_bytes
        .ok_or_else(|| AppError::BadRequest("field file wajib diisi".to_string()))?;
    let outcome = collections::upload_pdf_to_collection(&state, &collection_id, fields, &bytes).await?;
    Ok(Json(json!({
        "paper": outcome.paper,
        "warnings": outcome.warnings,
    })))
}

pub async fn start_chat(
    State(state): State<AppState>,
    Json(request): Json<ChatRequest>,
) -> Result<Json<Value>, AppError> {
    if request.message.trim().is_empty() {
        return Err(AppError::BadRequest(
            "pesan tidak boleh kosong".to_string(),
        ));
    }
    if request.collection_id.trim().is_empty() {
        return Err(AppError::BadRequest(
            "koleksi harus dipilih".to_string(),
        ));
    }
    let job_id = store::create_job(&state.db, "chat").await?;
    let worker_state = state.clone();
    let worker_job_id = job_id.clone();
    tokio::spawn(async move {
        run_chat_job(worker_state, worker_job_id, request).await;
    });
    Ok(Json(json!({ "job_id": job_id })))
}

pub async fn start_compare(
    State(state): State<AppState>,
    Path(collection_id): Path<String>,
    Json(request): Json<CompareRequest>,
) -> Result<Json<Value>, AppError> {
    crate::compare::validate_selection(&state.db, &collection_id, &request.paper_ids).await?;
    let job_id = store::create_job(&state.db, "compare").await?;
    let worker_state = state.clone();
    let worker_job_id = job_id.clone();
    tokio::spawn(async move {
        run_compare_job(worker_state, worker_job_id, collection_id, request).await;
    });
    Ok(Json(json!({ "job_id": job_id })))
}

fn is_safe_file_hash(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

pub async fn get_paper_pdf(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let paper = store::get_paper(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("paper {id} tidak ditemukan")))?;
    pdf_response_for_paper(&state, &paper).await
}

pub async fn get_collection_paper_pdf(
    State(state): State<AppState>,
    Path((collection_id, doc_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    if !store::collection_contains_paper(&state.db, &collection_id, &doc_id).await? {
        return Err(AppError::NotFound(format!(
            "dokumen {doc_id} tidak ditemukan di koleksi {collection_id}"
        )));
    }
    let paper = store::get_paper(&state.db, &doc_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("paper {doc_id} tidak ditemukan")))?;
    pdf_response_for_paper(&state, &paper).await
}

async fn pdf_response_for_paper(state: &AppState, paper: &Paper) -> Result<Response, AppError> {
    if paper.abstract_only {
        return Err(AppError::NotFound(
            "paper ini hanya memiliki abstrak; PDF tidak tersedia".to_string(),
        ));
    }
    let path = if let Some(relative) = paper
        .pdf_rel_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let root = workspace::current_root(
            &state.db,
            std::path::Path::new(&state.config.workspace_root),
        )
        .await?;
        workspace::resolve_relative(&root, relative)?
    } else {
        let hash = paper
            .file_hash
            .as_deref()
            .filter(|hash| is_safe_file_hash(hash))
            .ok_or_else(|| AppError::NotFound("PDF paper ini tidak tersimpan".to_string()))?;
            std::path::Path::new(&state.config.data_dir)
            .join("pdfs")
            .join(format!("{hash}.pdf"))
    };
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::NotFound("PDF paper ini tidak tersimpan".to_string()));
        }
        Err(err) => return Err(AppError::Io(err)),
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=\"paper.pdf\""),
    );
    Ok((StatusCode::OK, headers, bytes).into_response())
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    pub collection_id: Option<String>,
    pub kind: Option<String>,
}

pub async fn list_history(
    State(state): State<AppState>,
    Query(params): Query<HistoryQuery>,
) -> Result<Json<Value>, AppError> {
    let collection_id = params
        .collection_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let kind = params
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|kind| !kind.is_empty());
    let entries = history::list_history(&state.db, collection_id, kind).await?;
    let items: Vec<Value> = entries
        .into_iter()
        .map(|entry| {
            let title = sessions::display_title(&entry);
            let sources: Value = serde_json::from_str(&entry.sources_json)
                .unwrap_or_else(|_| Value::Array(Vec::new()));
            let paper_ids: Value = serde_json::from_str(&entry.paper_ids_json)
                .unwrap_or_else(|_| Value::Array(Vec::new()));
            let filters: Option<Value> = entry
                .filters_json
                .as_deref()
                .and_then(|raw| serde_json::from_str(raw).ok());
            json!({
                "id": entry.id,
                "collection_id": entry.collection_id,
                "kind": entry.kind,
                "kind_label": history::kind_label(&entry.kind),
                "title": title,
                "session_title": entry.session_title,
                "status": entry.status,
                "has_results": entry.results_json.is_some(),
                "question": entry.question,
                "answer": entry.answer,
                "sources": sources,
                "paper_ids": paper_ids,
                "filters": filters,
                "llm_model": entry.llm_model,
                "embed_model": entry.embed_model,
                "created_at": entry.created_at,
            })
        })
        .collect();
    Ok(Json(json!({ "entries": items })))
}

#[derive(Debug, Deserialize)]
pub struct SessionListQuery {
    pub kind: Option<String>,
    pub collection_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub async fn list_sessions(
    State(state): State<AppState>,
    Query(params): Query<SessionListQuery>,
) -> Result<Json<Value>, AppError> {
    let kind = params
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|kind| !kind.is_empty());
    let collection_id = params
        .collection_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let limit = params.limit.unwrap_or(100).clamp(1, 200);
    let offset = params.offset.unwrap_or(0).max(0);
    let sessions = sessions::list_sessions(&state.db, kind, collection_id, limit, offset).await?;
    Ok(Json(json!({ "sessions": sessions })))
}

pub async fn get_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let session = sessions::get_session(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("sesi {id} tidak ditemukan")))?;
    Ok(Json(json!({ "session": session })))
}

pub async fn delete_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    if !sessions::delete_session(&state.db, &id).await? {
        return Err(AppError::NotFound(format!("sesi {id} tidak ditemukan")));
    }
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Debug, Deserialize)]
pub struct RenameSessionRequest {
    pub title: String,
}

pub async fn rename_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RenameSessionRequest>,
) -> Result<Json<Value>, AppError> {
    let title = request.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest(
            "judul sesi tidak boleh kosong".to_string(),
        ));
    }
    if title.chars().count() > 200 {
        return Err(AppError::BadRequest(
            "judul sesi maksimal 200 karakter".to_string(),
        ));
    }
    let session = sessions::rename_session(&state.db, &id, title)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("sesi {id} tidak ditemukan")))?;
    Ok(Json(json!({ "session": session })))
}

#[derive(Debug, Deserialize)]
pub struct ExportQuery {
    pub format: String,
    pub paper_id: Option<String>,
    pub collection_id: Option<String>,
}

pub async fn export_citations(
    State(state): State<AppState>,
    Query(params): Query<ExportQuery>,
) -> Result<Response, AppError> {
    let format = ExportFormat::parse(&params.format)?;
    let paper_id = params
        .paper_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let collection_id = params
        .collection_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let papers = match (paper_id, collection_id) {
        (Some(id), None) => {
            let paper = store::get_paper(&state.db, id)
                .await?
                .ok_or_else(|| AppError::NotFound(format!("paper {id} tidak ditemukan")))?;
            vec![paper]
        }
        (None, Some(id)) => {
            let papers = collections::list_collection_papers(&state.db, id).await?;
            if papers.is_empty() {
                return Err(AppError::BadRequest(
                    "koleksi ini belum memiliki paper untuk diekspor".to_string(),
                ));
            }
            papers
        }
        (Some(_), Some(_)) => {
            return Err(AppError::BadRequest(
                "pilih salah satu: paper_id atau collection_id".to_string(),
            ));
        }
        (None, None) => {
            return Err(AppError::BadRequest(
                "paper_id atau collection_id wajib diisi".to_string(),
            ));
        }
    };
    let body = export::export_citations(&papers, format);
    let disposition = HeaderValue::from_static(match format {
        ExportFormat::Apa => "attachment; filename=\"citations-apa.txt\"",
        ExportFormat::Ieee => "attachment; filename=\"citations-ieee.txt\"",
        ExportFormat::Bibtex => "attachment; filename=\"citations.bib\"",
    });
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CONTENT_DISPOSITION, disposition);
    Ok((StatusCode::OK, headers, body).into_response())
}

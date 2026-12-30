// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use axum::Json;
use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::capabilities::chat::{ChatStart, ChatStartOutput};
use crate::capabilities::collections::{
    CollectionOutput, CollectionsCompare, CollectionsCompareInput, CollectionsCreate,
    CollectionsCreateInput, CollectionsDelete, CollectionsDeleteInput, CollectionsList,
    CollectionsListOutput, CollectionsPapersList, CollectionsPapersListInput,
    CollectionsPapersRemove, CollectionsPapersRemoveInput, CollectionsPapersSave,
    CollectionsPapersSaveInput, CollectionsPapersUpload, CollectionsPapersUploadInput,
    CollectionsRename, CollectionsRenameInput, DeletedOutput, JobIdOutput, PaperOutput,
    PapersOutput, RemovedOutput, UploadOutput,
};
use crate::capabilities::export::{
    ExportCitations, ExportCitationsInput, ExportCitationsOutput,
};
use crate::capabilities::history::{HistoryList, HistoryListInput, HistoryListOutput};
use crate::capabilities::jobs::{JobsGet, JobsGetInput, JobsGetOutput};
use crate::capabilities::papers::{
    CollectionsPapersPdfGet, CollectionsPapersPdfGetInput, PapersPdfGet, PapersPdfGetInput,
};
use crate::capabilities::search::{SearchStart, SearchStartOutput};
use crate::capabilities::sessions::{
    SessionOutput, SessionsDelete, SessionsDeleteInput, SessionsDeletedOutput, SessionsGet,
    SessionsGetInput, SessionsList, SessionsListInput, SessionsListOutput, SessionsRename,
    SessionsRenameInput,
};
use crate::capabilities::settings::{
    SettingsWorkspaceGet, SettingsWorkspaceUpdate, SettingsWorkspaceUpdateInput,
    WorkspaceSettingsOutput,
};
use crate::capabilities::{CapContext, CapError, Capability, EmptyInput};
use crate::chat::ChatRequest;
use crate::collections::UploadFields;
use crate::compare::CompareRequest;
use crate::errors::AppError;
use crate::models::Paper;
use crate::search::{SearchEvent, SearchRequest};
use crate::sessions;

static JURNAL_BSI_SYNC_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Debug, Deserialize, Default)]
pub struct JurnalBsiSyncRequest {
    #[serde(default)]
    pub full: bool,
}

pub async fn jurnal_bsi_status(State(state): State<AppState>) -> Result<Json<serde_json::Value>, AppError> {
    let base_url = crate::oai_pmh::JURNAL_BSI_OAI_URL;
    let total_stored = crate::oai_pmh::count_local_records(&state.db, base_url).await?;
    let sync_state = crate::oai_pmh::get_sync_state(&state.db, base_url).await?;
    let running = JURNAL_BSI_SYNC_RUNNING.load(std::sync::atomic::Ordering::SeqCst);
    Ok(Json(serde_json::json!({
        "base_url": base_url,
        "total_stored": total_stored,
        "last_sync_utc": sync_state.last_sync_utc,
        "last_record_count": sync_state.last_record_count,
        "running": running,
    })))
}

pub async fn jurnal_bsi_sync(
    State(state): State<AppState>,
    body: Option<Json<JurnalBsiSyncRequest>>,
) -> Result<Json<serde_json::Value>, AppError> {
    let full = body.map(|b| b.full).unwrap_or(false);
    if JURNAL_BSI_SYNC_RUNNING
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        )
        .is_err()
    {
        return Ok(Json(serde_json::json!({
            "started": false,
            "running": true,
            "message": "Sinkronisasi UBSI e-Journal sedang berjalan."
        })));
    }
    let db = state.db.clone();
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let ua = crate::source_http::user_agent("");
        let result = crate::oai_pmh::sync_endpoint(
            &db,
            &client,
            crate::oai_pmh::JURNAL_BSI_OAI_URL,
            None,
            !full,
            &ua,
        )
        .await;
        match result {
            Ok((upserted, deleted, total)) => {
                tracing::info!(upserted, deleted, total, "sync OAI-PMH UBSI e-Journal selesai");
            }
            Err(err) => {
                tracing::warn!(error = %err, "sync OAI-PMH UBSI e-Journal gagal");
            }
        }
        JURNAL_BSI_SYNC_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    Ok(Json(serde_json::json!({
        "started": true,
        "running": true,
        "mode": if full { "full" } else { "incremental" },
        "message": "Sinkronisasi UBSI e-Journal dimulai di latar belakang."
    })))
}

pub async fn start_search(
    State(state): State<AppState>,
    Json(request): Json<SearchRequest>,
) -> Result<Json<SearchStartOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(SearchStart::run(&ctx, request).await?))
}

pub async fn start_relation(
    State(state): State<AppState>,
    Json(request): Json<crate::relation::RelationRequest>,
) -> Result<Json<JobIdOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(crate::capabilities::relation::RelationStart::run(&ctx, request).await?))
}

pub async fn save_relation_bundle(
    State(state): State<AppState>,
    Json(request): Json<crate::relation::bundle::SaveBundleRequest>,
) -> Result<Json<crate::relation::bundle::SaveBundleResponse>, AppError> {
    Ok(Json(
        crate::relation::bundle::save_bundle(&state, request).await?,
    ))
}

pub async fn get_collection_relation_bundle(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Option<crate::relation::bundle::RelationBundle>>, AppError> {
    Ok(Json(
        crate::relation::bundle::get_bundle_for_collection(&state.db, &id).await?,
    ))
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
    // Cancelling this token aborts pending HTTP requests in the worker when the
    // client closes the SSE stream (user pressed "Batalkan").
    let cancel = tokio_util::sync::CancellationToken::new();
    let worker_cancel = cancel.clone();
    tokio::spawn(async move {
        crate::source_http::SEARCH_CANCEL
            .scope(worker_cancel, async move {
                crate::search::run_search_stream_job(
                    worker_state,
                    worker_session_id,
                    request,
                    sender,
                )
                .await;
            })
            .await;
    });
    struct CancelOnDrop(tokio_util::sync::CancellationToken);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }
    let stream = futures::stream::unfold(
        (receiver, CancelOnDrop(cancel)),
        |(mut receiver, guard)| async move {
            receiver.recv().await.map(|event| {
                let name = event.event_name();
                let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_string());
                let payload = format!("event: {name}\ndata: {data}\n\n");
                (
                    Ok::<_, std::io::Error>(axum::body::Bytes::from(payload)),
                    (receiver, guard),
                )
            })
        },
    );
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
) -> Result<Json<JobsGetOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(JobsGet::run(&ctx, JobsGetInput { id }).await?))
}

pub async fn get_workspace_settings(
    State(state): State<AppState>,
) -> Result<Json<WorkspaceSettingsOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(SettingsWorkspaceGet::run(&ctx, EmptyInput {}).await?))
}

pub async fn update_workspace_settings(
    State(state): State<AppState>,
    Json(request): Json<SettingsWorkspaceUpdateInput>,
) -> Result<Json<WorkspaceSettingsOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(SettingsWorkspaceUpdate::run(&ctx, request).await?))
}

pub async fn list_collections(
    State(state): State<AppState>,
) -> Result<Json<CollectionsListOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(CollectionsList::run(&ctx, EmptyInput {}).await?))
}

pub async fn create_collection(
    State(state): State<AppState>,
    Json(request): Json<CollectionsCreateInput>,
) -> Result<Json<CollectionOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(CollectionsCreate::run(&ctx, request).await?))
}

#[derive(Debug, Deserialize)]
pub struct NameRequest {
    pub name: String,
}

pub async fn rename_collection(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<NameRequest>,
) -> Result<Json<CollectionOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsRename::run(
            &ctx,
            CollectionsRenameInput {
                id,
                name: request.name,
            },
        )
        .await?,
    ))
}

pub async fn delete_collection(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<DeletedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsDelete::run(&ctx, CollectionsDeleteInput { id }).await?,
    ))
}

pub async fn list_collection_papers(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<PapersOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsPapersList::run(&ctx, CollectionsPapersListInput { id }).await?,
    ))
}

pub async fn save_paper(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(paper): Json<Paper>,
) -> Result<Json<PaperOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsPapersSave::run(&ctx, CollectionsPapersSaveInput { id, paper }).await?,
    ))
}

pub async fn remove_paper(
    State(state): State<AppState>,
    Path((id, paper_id)): Path<(String, String)>,
) -> Result<Json<RemovedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsPapersRemove::run(&ctx, CollectionsPapersRemoveInput { id, paper_id }).await?,
    ))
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
) -> Result<Json<UploadOutput>, CapError> {
    let mut fields = UploadFields::default();
    let mut file_bytes: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| CapError::bad_request(format!("form unggah tidak valid: {err}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "file" => {
                let bytes = field.bytes().await.map_err(|err| {
                    CapError::bad_request(format!("file unggahan tidak valid: {err}"))
                })?;
                file_bytes = Some(bytes.to_vec());
            }
            "paper" => {
                let value = field.text().await.map_err(|err| {
                    CapError::bad_request(format!("field {name} tidak valid: {err}"))
                })?;
                if !value.trim().is_empty() {
                    fields.paper = Some(serde_json::from_str(&value).map_err(|err| {
                        CapError::bad_request(format!("metadata paper tidak valid: {err}"))
                    })?);
                }
            }
            "doi" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| {
                        CapError::bad_request(format!("field {name} tidak valid: {err}"))
                    })?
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
                    .map_err(|err| {
                        CapError::bad_request(format!("field {name} tidak valid: {err}"))
                    })?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    fields.title = Some(value);
                }
            }
            "authors" => {
                let value = field.text().await.map_err(|err| {
                    CapError::bad_request(format!("field {name} tidak valid: {err}"))
                })?;
                let authors = parse_authors(&value);
                if !authors.is_empty() {
                    fields.authors = Some(authors);
                }
            }
            "year" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| {
                        CapError::bad_request(format!("field {name} tidak valid: {err}"))
                    })?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    let year = value
                        .parse::<i32>()
                        .map_err(|_| CapError::bad_request("tahun harus berupa angka"))?;
                    fields.year = Some(year);
                }
            }
            "journal" => {
                let value = field
                    .text()
                    .await
                    .map_err(|err| {
                        CapError::bad_request(format!("field {name} tidak valid: {err}"))
                    })?
                    .trim()
                    .to_string();
                if !value.is_empty() {
                    fields.journal = Some(value);
                }
            }
            _ => {}
        }
    }
    let file = file_bytes.ok_or_else(|| CapError::bad_request("field file wajib diisi"))?;
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsPapersUpload::run(
            &ctx,
            CollectionsPapersUploadInput {
                id: collection_id,
                paper: fields.paper,
                doi: fields.doi,
                title: fields.title,
                authors: fields.authors,
                year: fields.year,
                journal: fields.journal,
                file,
            },
        )
        .await?,
    ))
}

pub async fn start_chat(
    State(state): State<AppState>,
    Json(request): Json<ChatRequest>,
) -> Result<Json<ChatStartOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(ChatStart::run(&ctx, request).await?))
}

pub async fn start_compare(
    State(state): State<AppState>,
    Path(collection_id): Path<String>,
    Json(request): Json<CompareRequest>,
) -> Result<Json<JobIdOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        CollectionsCompare::run(
            &ctx,
            CollectionsCompareInput {
                collection_id,
                paper_ids: request.paper_ids,
                question: request.question,
            },
        )
        .await?,
    ))
}

fn pdf_response(bytes: Vec<u8>) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=\"paper.pdf\""),
    );
    (StatusCode::OK, headers, bytes).into_response()
}

pub async fn get_paper_pdf(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, CapError> {
    let ctx = CapContext::from(&state);
    let output = PapersPdfGet::run(&ctx, PapersPdfGetInput { id }).await?;
    Ok(pdf_response(output.bytes))
}

pub async fn get_collection_paper_pdf(
    State(state): State<AppState>,
    Path((collection_id, doc_id)): Path<(String, String)>,
) -> Result<Response, CapError> {
    let ctx = CapContext::from(&state);
    let output = CollectionsPapersPdfGet::run(
        &ctx,
        CollectionsPapersPdfGetInput {
            collection_id,
            doc_id,
        },
    )
    .await?;
    Ok(pdf_response(output.bytes))
}

pub async fn list_history(
    State(state): State<AppState>,
    Query(params): Query<HistoryListInput>,
) -> Result<Json<HistoryListOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(HistoryList::run(&ctx, params).await?))
}

pub async fn list_sessions(
    State(state): State<AppState>,
    Query(params): Query<SessionsListInput>,
) -> Result<Json<SessionsListOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(SessionsList::run(&ctx, params).await?))
}

pub async fn get_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(SessionsGet::run(&ctx, SessionsGetInput { id }).await?))
}

pub async fn delete_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionsDeletedOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        SessionsDelete::run(&ctx, SessionsDeleteInput { id }).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct RenameSessionRequest {
    pub title: String,
}

pub async fn rename_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RenameSessionRequest>,
) -> Result<Json<SessionOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(
        SessionsRename::run(
            &ctx,
            SessionsRenameInput {
                id,
                title: request.title,
            },
        )
        .await?,
    ))
}

pub async fn export_citations(
    State(state): State<AppState>,
    Query(params): Query<ExportCitationsInput>,
) -> Result<Response, CapError> {
    let ctx = CapContext::from(&state);
    let output = ExportCitations::run(&ctx, params).await?;
    let disposition = format!("attachment; filename=\"{}\"", output.filename);
    let disposition = HeaderValue::from_str(&disposition)
        .map_err(|err| CapError::internal(format!("header ekspor tidak valid: {err}")))?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CONTENT_DISPOSITION, disposition);
    Ok((StatusCode::OK, headers, output.content).into_response())
}

/// JSON variant used by the UI export dialog. Unlike the GET endpoint this
/// accepts the full paper metadata in the request body, so exporting a fresh
/// search result does not depend on the paper already existing in SQLite.
pub async fn export_citations_json(
    State(state): State<AppState>,
    Json(input): Json<ExportCitationsInput>,
) -> Result<Json<ExportCitationsOutput>, CapError> {
    let ctx = CapContext::from(&state);
    Ok(Json(ExportCitations::run(&ctx, input).await?))
}

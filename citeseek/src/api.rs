use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};

use crate::AppState;
use crate::errors::AppError;
use crate::search::{SearchRequest, run_search_job};
use crate::store;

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

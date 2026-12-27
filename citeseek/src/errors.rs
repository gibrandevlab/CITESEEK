// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
#[allow(dead_code)] // Some variants are used starting in later milestones.
pub enum AppError {
    #[error("konfigurasi tidak lengkap: {0}")]
    Config(String),
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("migrasi database gagal: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("kesalahan I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON tidak valid: {0}")]
    Json(#[from] serde_json::Error),
    /// The message carries its own context (e.g. "paper X tidak ditemukan"),
    /// so the user does not see a redundant generic prefix.
    #[error("{0}")]
    NotFound(String),
    /// Like NotFound, validation messages are written as complete sentences.
    #[error("{0}")]
    BadRequest(String),
    #[error("kesalahan internal: {0}")]
    Internal(String),
    #[error("layanan eksternal gagal: {0}")]
    External(String),
    #[error("respons layanan eksternal tidak valid: {0}")]
    InvalidResponse(String),
    /// Structured failure from one metadata source (kind, HTTP status, ...).
    #[error("{0}")]
    Source(Box<crate::source_error::SourceError>),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match self {
            AppError::Config(_) | AppError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            AppError::Database(_)
            | AppError::Migration(_)
            | AppError::Io(_)
            | AppError::Json(_) => StatusCode::INTERNAL_SERVER_ERROR,
            AppError::External(_) | AppError::InvalidResponse(_) | AppError::Source(_) => {
                StatusCode::BAD_GATEWAY
            }
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
        };
        let message = self.to_string();
        (status, Json(json!({ "error": message }))).into_response()
    }
}

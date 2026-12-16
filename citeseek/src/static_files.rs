// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::path::{Path, PathBuf};

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::errors::AppError;
use crate::workspace;

/// Directory holding the embedded-or-filesystem static assets.
pub fn static_root() -> PathBuf {
    if let Ok(value) = std::env::var("CITESEEK_STATIC_DIR")
        && !value.trim().is_empty()
    {
        return PathBuf::from(value.trim());
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("static");
    if manifest.exists() {
        return manifest;
    }
    PathBuf::from("static")
}

pub fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml",
        _ => "application/octet-stream",
    }
}

pub async fn serve_static(
    State(_state): State<AppState>,
    AxumPath(path): AxumPath<String>,
) -> Result<Response, AppError> {
    if let Some((mime, body)) = embedded_asset(&path) {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        return Ok((StatusCode::OK, headers, body).into_response());
    }
    let root = static_root();
    let full = workspace::resolve_relative(&root, &path)?;
    if !full.is_file() {
        return Err(AppError::NotFound("berkas statis tidak ditemukan".to_string()));
    }
    let bytes = tokio::fs::read(&full).await?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(mime_for(&full)),
    );
    Ok((StatusCode::OK, headers, bytes).into_response())
}

/// Shell assets are embedded so they also work from a standalone release
/// binary that has no `static/` directory next to it.
fn embedded_asset(path: &str) -> Option<(&'static str, &'static str)> {
    match path.trim_start_matches('/') {
        "assets/citeseek-shell.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../static/assets/citeseek-shell.css"),
        )),
        "assets/citeseek-shell.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../static/assets/citeseek-shell.js"),
        )),
        _ => None,
    }
}

/// Serves the untouched official viewer.html with the CiteSeek companion
/// script injected right before `</body>`.
pub async fn serve_viewer(State(_state): State<AppState>) -> Result<Response, AppError> {
    let path = static_root().join("pdfjs").join("web").join("viewer.html");
    let html = tokio::fs::read_to_string(&path)
        .await
        .map_err(|_| AppError::NotFound("berkas viewer tidak ditemukan".to_string()))?;
    let injected = html.replace(
        "</body>",
        "<script src=\"citeseek-viewer.js\"></script>\n</body>",
    );
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok((StatusCode::OK, headers, injected).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mjs_is_served_as_javascript() {
        assert_eq!(mime_for(Path::new("viewer.mjs")), "text/javascript; charset=utf-8");
        assert_eq!(mime_for(Path::new("pdf.worker.mjs")), "text/javascript; charset=utf-8");
        assert_eq!(mime_for(Path::new("viewer.css")), "text/css; charset=utf-8");
        assert_eq!(mime_for(Path::new("viewer.html")), "text/html; charset=utf-8");
        assert_eq!(mime_for(Path::new("x.wasm")), "application/wasm");
        assert_eq!(mime_for(Path::new("x.bin")), "application/octet-stream");
    }

    #[test]
    fn static_path_rejects_traversal() {
        let root = Path::new("static");
        assert!(workspace::resolve_relative(root, "pdfjs/web/viewer.html").is_ok());
        assert!(workspace::resolve_relative(root, "../Cargo.toml").is_err());
        assert!(workspace::resolve_relative(root, "pdfjs/../../secret.txt").is_err());
        assert!(workspace::resolve_relative(root, "/etc/passwd").is_err());
        assert!(workspace::resolve_relative(root, "C:\\Windows\\win.ini").is_err());
    }

    #[test]
    fn shell_assets_are_embedded() {
        assert!(embedded_asset("assets/citeseek-shell.css").is_some());
        assert!(embedded_asset("/assets/citeseek-shell.js").is_some());
        assert!(embedded_asset("assets/other.js").is_none());
    }
}

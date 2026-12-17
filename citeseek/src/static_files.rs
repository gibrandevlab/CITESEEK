// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::errors::AppError;
use crate::workspace;

/// Explicit external static/resource directory set by the embedding shell
/// (e.g. Tauri `bundle.resources`). Takes precedence over auto-detection.
static STATIC_DIR_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Register an external static directory at runtime. Returns `false` if another
/// directory was already registered (the first one wins).
pub fn set_static_dir(path: impl Into<PathBuf>) -> bool {
    STATIC_DIR_OVERRIDE.set(path.into()).is_ok()
}

/// Directory holding static assets when they are shipped as external resources.
/// Resolution order:
/// 1. `CITESEEK_STATIC_DIR` environment variable
/// 2. [`set_static_dir`] override (Tauri resource dir)
/// 3. resource directories next to the executable
/// 4. build-time `static/` in debug builds only
/// 5. legacy `static` relative path
///
/// If no external directory exists, the embedded assets (feature
/// `embed-static`) are served by the handlers instead.
pub fn static_root() -> PathBuf {
    if let Ok(value) = std::env::var("CITESEEK_STATIC_DIR")
        && !value.trim().is_empty()
    {
        return PathBuf::from(value.trim());
    }
    if let Some(dir) = STATIC_DIR_OVERRIDE.get() {
        return dir.clone();
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidates = [
            dir.join("static"),
            dir.join("resources").join("static"),
            dir.join("..").join("Resources").join("static"),
            dir.join("..").join("resources").join("static"),
        ];
        if let Some(found) = candidates.into_iter().find(|path| path.is_dir()) {
            return found;
        }
    }
    #[cfg(debug_assertions)]
    {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("static");
        if manifest.exists() {
            return manifest;
        }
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
    let root = static_root();
    let full = workspace::resolve_relative(&root, &path)?;
    if full.is_file() {
        let bytes = tokio::fs::read(&full).await?;
        let headers = static_headers(mime_for(&full));
        return Ok((StatusCode::OK, headers, bytes).into_response());
    }
    if let Some((mime, body)) = embedded_asset(&path) {
        return Ok((StatusCode::OK, static_headers(mime), body).into_response());
    }
    Err(AppError::NotFound("berkas statis tidak ditemukan".to_string()))
}

fn static_headers(mime: &'static str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers
}

/// Embedded fallback. With the `embed-static` feature the entire `static/`
/// tree (including `pdfjs/` and `pdfjs/web/citeseek-viewer.js`) is compiled in.
#[cfg(feature = "embed-static")]
static EMBEDDED_STATIC: include_dir::Dir<'static> =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/static");

#[cfg(feature = "embed-static")]
fn safe_embedded_path(path: &str) -> Option<PathBuf> {
    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':')
        || trimmed
            .split(['/', '\\'])
            .any(|part| part == ".." || part == ".")
    {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

#[cfg(feature = "embed-static")]
fn embedded_static_file(path: &str) -> Option<&'static [u8]> {
    let safe = safe_embedded_path(path)?;
    EMBEDDED_STATIC
        .get_file(&safe)
        .map(|file| file.contents())
}

#[cfg(not(feature = "embed-static"))]
fn embedded_static_file(_path: &str) -> Option<&'static [u8]> {
    None
}

/// Shell assets are always embedded so the UI shell also works from a
/// standalone release binary that has no `static/` directory next to it.
fn embedded_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let trimmed = path.trim_start_matches('/');
    if let Some(bytes) = embedded_static_file(trimmed) {
        return Some((mime_for(Path::new(trimmed)), bytes));
    }
    match trimmed {
        "assets/citeseek-shell.css" => Some((
            "text/css; charset=utf-8",
            include_str!("../static/assets/citeseek-shell.css").as_bytes(),
        )),
        "assets/citeseek-shell.js" => Some((
            "text/javascript; charset=utf-8",
            include_str!("../static/assets/citeseek-shell.js").as_bytes(),
        )),
        _ => None,
    }
}

/// Serves the untouched official viewer.html with the CiteSeek companion
/// script injected right before `</body>`.
pub async fn serve_viewer(State(_state): State<AppState>) -> Result<Response, AppError> {
    let viewer_rel = Path::new("pdfjs").join("web").join("viewer.html");
    let external = static_root().join(&viewer_rel);
    let html = if external.is_file() {
        tokio::fs::read_to_string(&external).await?
    } else if let Some(bytes) = embedded_static_file("pdfjs/web/viewer.html") {
        String::from_utf8(bytes.to_vec())
            .map_err(|_| AppError::Internal("viewer.html embedded bukan UTF-8".to_string()))?
    } else {
        return Err(AppError::NotFound("berkas viewer tidak ditemukan".to_string()));
    };
    let injected = html.replace(
        "</body>",
        "<script src=\"citeseek-viewer.js\"></script>\n</body>",
    );
    let headers = static_headers("text/html; charset=utf-8");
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

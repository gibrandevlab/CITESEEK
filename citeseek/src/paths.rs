// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Platform-aware locations for user data and bundled resources.
use std::env;
use std::path::{Path, PathBuf};

use crate::errors::AppError;

/// Default per-user application data directory:
/// - Windows: `%APPDATA%\CiteSeek`
/// - macOS: `~/Library/Application Support/CiteSeek`
/// - Linux/other Unix: `~/.local/share/citeseek`
pub fn default_data_dir() -> Result<PathBuf, AppError> {
    if cfg!(windows) {
        if let Ok(appdata) = env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return Ok(PathBuf::from(appdata.trim()).join("CiteSeek"));
        }
        if let Ok(profile) = env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return Ok(PathBuf::from(profile.trim())
                .join("AppData")
                .join("Roaming")
                .join("CiteSeek"));
        }
        return Err(AppError::Config(
            "tidak dapat menentukan folder data CiteSeek: APPDATA/USERPROFILE kosong".to_string(),
        ));
    }
    if cfg!(target_os = "macos") {
        if let Ok(home) = env::var("HOME")
            && !home.trim().is_empty()
        {
            return Ok(PathBuf::from(home.trim())
                .join("Library")
                .join("Application Support")
                .join("CiteSeek"));
        }
        return Err(AppError::Config(
            "tidak dapat menentukan folder data CiteSeek: HOME kosong".to_string(),
        ));
    }
    if let Ok(home) = env::var("HOME")
        && !home.trim().is_empty()
    {
        return Ok(PathBuf::from(home.trim())
            .join(".local")
            .join("share")
            .join("citeseek"));
    }
    if let Ok(xdg) = env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return Ok(PathBuf::from(xdg.trim()).join("citeseek"));
    }
    Err(AppError::Config(
        "tidak dapat menentukan folder data CiteSeek: HOME/XDG_DATA_HOME kosong".to_string(),
    ))
}

/// Resolve the data directory and create it if missing.
///
/// Precedence: explicit `override_dir` (desktop/Tauri), then `DATA_DIR`
/// environment variable, then [`default_data_dir`]. The returned path is never
/// relative to the installation directory unless the caller explicitly asked
/// for a relative `override_dir`/`DATA_DIR`.
pub fn resolve_data_dir(override_dir: Option<&Path>) -> Result<PathBuf, AppError> {
    let dir = match override_dir {
        Some(path) => path.to_path_buf(),
        None => match env::var("DATA_DIR") {
            Ok(raw) if !raw.trim().is_empty() => PathBuf::from(raw.trim()),
            _ => default_data_dir()?,
        },
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Locate `scripts/pdf_to_md.py` without depending on the build-time manifest
/// directory in release builds. Returns the conventional relative path when
/// nothing is found; callers treat a missing script as an optional fallback.
pub fn resolve_pdf_script() -> PathBuf {
    if let Ok(raw) = env::var("CITESEEK_PDF_SCRIPT")
        && !raw.trim().is_empty()
    {
        return PathBuf::from(raw.trim());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(resources) = env::var("CITESEEK_RESOURCE_DIR")
        && !resources.trim().is_empty()
    {
        candidates.push(
            PathBuf::from(resources.trim())
                .join("scripts")
                .join("pdf_to_md.py"),
        );
    }
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("scripts").join("pdf_to_md.py"));
        candidates.push(
            dir.join("resources")
                .join("scripts")
                .join("pdf_to_md.py"),
        );
        candidates.push(
            dir.join("..")
                .join("Resources")
                .join("scripts")
                .join("pdf_to_md.py"),
        );
    }
    candidates.push(PathBuf::from("scripts").join("pdf_to_md.py"));
    #[cfg(debug_assertions)]
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("scripts")
            .join("pdf_to_md.py"),
    );
    for candidate in &candidates {
        if candidate.is_file() {
            return candidate.clone();
        }
    }
    PathBuf::from("scripts").join("pdf_to_md.py")
}

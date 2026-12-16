// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::path::{Component, Path, PathBuf};

use sqlx::SqlitePool;

use crate::errors::AppError;

pub const WORKSPACE_SETTING_KEY: &str = "workspace_root";
const MAX_NAME_CHARS: usize = 120;

/// Default collection PDF workspace: `CITESEEK_WORKSPACE_ROOT`, else the OS
/// Documents folder. No extra crate is needed for this lookup.
pub fn default_workspace_root() -> PathBuf {
    if let Ok(value) = std::env::var("CITESEEK_WORKSPACE_ROOT")
        && !value.trim().is_empty()
    {
        return PathBuf::from(value.trim());
    }
    if cfg!(windows)
        && let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.trim().is_empty()
    {
        return PathBuf::from(profile).join("Documents").join("CiteSeek");
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join("Documents").join("CiteSeek");
    }
    PathBuf::from("citeseek-workspace")
}

/// Stored setting wins; otherwise use the startup/default root.
pub async fn current_root(
    pool: &SqlitePool,
    fallback: &Path,
) -> Result<PathBuf, AppError> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
            .bind(WORKSPACE_SETTING_KEY)
            .fetch_optional(pool)
            .await?;
    let root = stored
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| fallback.to_path_buf());
    Ok(root)
}

pub async fn save_root(pool: &SqlitePool, raw: &str) -> Result<PathBuf, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "path workspace tidak boleh kosong".to_string(),
        ));
    }
    let root = PathBuf::from(trimmed);
    if !root.is_absolute() {
        return Err(AppError::BadRequest(
            "path workspace harus berupa path absolut".to_string(),
        ));
    }
    tokio::fs::create_dir_all(&root).await?;
    sqlx::query(
        "INSERT INTO app_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(WORKSPACE_SETTING_KEY)
    .bind(trimmed)
    .execute(pool)
    .await?;
    Ok(root)
}

fn is_illegal_char(ch: char) -> bool {
    ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// Filesystem-safe collection folder name. Keeps readable words/spaces but
/// removes separators, control characters and reserved names.
pub fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|ch| if is_illegal_char(ch) { '_' } else { ch })
        .collect();
    let mut cleaned = cleaned
        .trim()
        .trim_matches(|ch| ch == '.' || ch == ' ')
        .to_string();
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", "_");
    }
    let mut name: String = cleaned.chars().take(MAX_NAME_CHARS).collect();
    if name.is_empty() || name == "." || name == ".." {
        name = "koleksi".to_string();
    }
    name
}

fn sanitize_token(raw: &str, max_chars: usize) -> String {
    let mut token = String::new();
    let mut last_underscore = false;
    for ch in raw.trim().chars() {
        let replacement = if is_illegal_char(ch) || ch.is_whitespace() {
            '_'
        } else {
            ch
        };
        if replacement == '_' {
            if last_underscore {
                continue;
            }
            last_underscore = true;
        } else {
            last_underscore = false;
        }
        token.push(replacement);
    }
    let token = token
        .trim_matches(|ch| ch == '_' || ch == '.' || ch == ' ')
        .to_string();
    let token: String = token.chars().take(max_chars).collect();
    if token.is_empty() || token == "." || token == ".." {
        "Tanpa_Nama".to_string()
    } else {
        token
    }
}

/// `<Year>_<FirstAuthor>_<ShortTitle>.pdf` with every component sanitized.
pub fn document_filename(year: Option<i32>, authors: &[String], title: &str) -> String {
    let year = year
        .map(|value| value.to_string())
        .unwrap_or_else(|| "Tanpa_Tahun".to_string());
    let author = authors
        .iter()
        .map(|value| value.trim())
        .find(|value| !value.is_empty())
        .unwrap_or("Anonim");
    let short_title: String = title
        .split_whitespace()
        .take(8)
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{}_{}_{}.pdf",
        sanitize_token(&year, 11),
        sanitize_token(author, 40),
        sanitize_token(&short_title, 80)
    )
}

/// Resolve a stored relative path inside the workspace root. Absolute paths,
/// `..`, root prefixes and empty values are rejected.
pub fn resolve_relative(root: &Path, relative: &str) -> Result<PathBuf, AppError> {
    let relative = relative.trim();
    if relative.is_empty() {
        return Err(AppError::BadRequest("path relatif kosong".to_string()));
    }
    let path = Path::new(relative);
    if path.is_absolute() {
        return Err(AppError::BadRequest(
            "path relatif tidak boleh absolut".to_string(),
        ));
    }
    let mut resolved = root.to_path_buf();
    for component in path.components() {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::BadRequest(
                    "path relatif tidak valid (traversal ditolak)".to_string(),
                ));
            }
        }
    }
    Ok(resolved)
}

/// Store relative paths with `/` separators so the database stays portable.
pub fn relative_path(root: &Path, path: &Path) -> Result<String, AppError> {
    let relative = path.strip_prefix(root).map_err(|_| {
        AppError::BadRequest("path PDF berada di luar workspace".to_string())
    })?;
    let parts: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return Err(AppError::BadRequest(
            "path PDF relatif kosong".to_string(),
        ));
    }
    Ok(parts.join("/"))
}

pub async fn ensure_collection_dir(
    root: &Path,
    collection_name: &str,
) -> Result<PathBuf, AppError> {
    let dir = root
        .join("collections")
        .join(sanitize_name(collection_name));
    tokio::fs::create_dir_all(&dir).await?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_name_strips_separators_and_traversal() {
        let name = sanitize_name("../../etc/passwd");
        assert!(!name.contains('/'));
        assert!(!name.contains('\\'));
        assert!(!name.contains(".."));
        assert_eq!(sanitize_name(".."), "koleksi");
        assert_eq!(sanitize_name("   "), "koleksi");
        assert_eq!(sanitize_name("a:b*c?"), "a_b_c_");
    }

    #[test]
    fn document_filename_is_safe_and_readable() {
        let name = document_filename(
            Some(2025),
            &["Penulis Uji".to_string()],
            "Kafein: Memori/Kerja? <Uji>",
        );
        assert!(name.ends_with(".pdf"));
        assert!(!name.contains('/'));
        assert!(!name.contains(':'));
        assert!(name.starts_with("2025_Penulis_Uji_"));
        assert_eq!(
            document_filename(None, &[], "   "),
            "Tanpa_Tahun_Anonim_Tanpa_Nama.pdf"
        );
    }

    #[test]
    fn resolve_relative_rejects_traversal_and_absolute_paths() {
        let root = Path::new("C:\\workspace");
        assert!(resolve_relative(root, "collections/Koleksi/paper.pdf").is_ok());
        assert!(resolve_relative(root, "../outside.pdf").is_err());
        assert!(resolve_relative(root, "collections/../../outside.pdf").is_err());
        assert!(resolve_relative(root, "/etc/passwd").is_err());
        assert!(resolve_relative(root, "C:\\Windows\\win.ini").is_err());
        assert!(resolve_relative(root, "  ").is_err());
    }

    #[test]
    fn relative_path_uses_forward_slashes() {
        let root = Path::new("C:\\workspace");
        let path = root.join("collections").join("Topik").join("paper.pdf");
        assert_eq!(
            relative_path(root, &path).unwrap(),
            "collections/Topik/paper.pdf"
        );
        assert!(relative_path(Path::new("C:\\other"), &path).is_err());
    }
}

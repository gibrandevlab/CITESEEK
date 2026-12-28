// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::embeddings::EmbeddingClient;
use crate::errors::AppError;
use crate::models::Paper;
use crate::store::{self, NewChunk};
use crate::workspace;

pub const MAX_PDF_BYTES: u64 = 50 * 1024 * 1024;
const MAX_CHUNK_WORDS: usize = 600;
const CHUNK_OVERLAP_WORDS: usize = 75;
const CONVERT_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageChunk {
    pub page: i32,
    pub markdown: String,
}

/// Normalize one page's extracted Markdown: trim trailing whitespace per line
/// and collapse runs of blank lines while keeping paragraph breaks.
pub fn clean_page_markdown(text: &str) -> String {
    let mut output = String::new();
    let mut blank_lines = 0usize;
    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            blank_lines += 1;
            if blank_lines > 1 {
                continue;
            }
        } else {
            blank_lines = 0;
        }
        output.push_str(trimmed);
        output.push('\n');
    }
    output.trim().to_string()
}

/// Render pages into one clean Markdown document with explicit
/// `<!-- page: N -->` markers before each page.
pub fn markdown_document(pages: &[PageChunk]) -> String {
    let mut output = String::new();
    for page in pages {
        let body = clean_page_markdown(&page.markdown);
        if body.is_empty() {
            continue;
        }
        output.push_str(&format!("<!-- page: {} -->\n{}\n\n", page.page, body));
    }
    output.trim_end().to_string()
}

fn parse_page_marker(line: &str) -> Option<i32> {
    let inner = line
        .trim()
        .strip_prefix("<!-- page:")?
        .strip_suffix("-->")?
        .trim();
    inner.parse::<i32>().ok()
}

/// Split a Markdown document produced by [`markdown_document`] back into
/// pages. Text before the first marker is treated as page 1 when present.
pub fn split_markdown_pages(markdown: &str) -> Vec<PageChunk> {
    let mut pages = Vec::new();
    let mut current_page = 1i32;
    let mut current_text = String::new();
    let mut has_marker = false;
    for line in markdown.lines() {
        if let Some(page) = parse_page_marker(line) {
            if !current_text.trim().is_empty() || has_marker {
                pages.push(PageChunk {
                    page: current_page,
                    markdown: current_text.trim().to_string(),
                });
            }
            current_text.clear();
            current_page = page;
            has_marker = true;
        } else {
            current_text.push_str(line);
            current_text.push('\n');
        }
    }
    if !current_text.trim().is_empty() || has_marker {
        pages.push(PageChunk {
            page: current_page,
            markdown: current_text.trim().to_string(),
        });
    }
    pages
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkDraft {
    pub page: Option<i32>,
    pub chunk_index: i64,
    pub text: String,
    pub is_abstract: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // Fields are useful for diagnostics/tests even when callers ignore them.
pub struct IngestResult {
    pub file_hash: String,
    pub chunk_count: usize,
    pub used_abstract: bool,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub fn is_pdf_header(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

async fn sha256_file(path: &Path) -> Result<String, AppError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn token_alpha(token: &str) -> String {
    token
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_lowercase()
}

fn token_is_number(token: &str) -> bool {
    let trimmed = token.trim_matches(|ch: char| !ch.is_alphanumeric());
    !trimmed.is_empty() && trimmed.chars().all(|ch| ch.is_numeric())
}

fn token_is_year(token: &str) -> bool {
    let trimmed = token.trim_matches(|ch: char| !ch.is_alphanumeric());
    trimmed.chars().count() == 4 && trimmed.chars().all(|ch| ch.is_numeric())
}

fn token_is_dash(token: &str) -> bool {
    let trimmed = token.trim();
    !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|ch| matches!(ch, '-' | '\u{2013}' | '\u{2014}'))
}

fn token_is_month(token: &str) -> bool {
    matches!(
        token_alpha(token).as_str(),
        "jan"
            | "january"
            | "feb"
            | "february"
            | "mar"
            | "march"
            | "apr"
            | "april"
            | "may"
            | "jun"
            | "june"
            | "jul"
            | "july"
            | "aug"
            | "august"
            | "sep"
            | "sept"
            | "september"
            | "oct"
            | "october"
            | "nov"
            | "november"
            | "dec"
            | "december"
    )
}

fn token_is_link(token: &str) -> bool {
    let trimmed = token.trim_matches(|ch: char| ch.is_ascii_punctuation());
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("www.")
        || lower.starts_with("doi.org/")
    {
        return true;
    }
    let parts = lower
        .split('.')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if parts.len() < 2 || lower.chars().count() < 5 {
        return false;
    }
    parts
        .last()
        .map(|part| {
            part.len() >= 2
                && part.chars().all(|ch| ch.is_ascii_alphabetic())
                && lower
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '/'))
        })
        .unwrap_or(false)
}

fn token_starts_lowercase(token: &str) -> bool {
    token
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .chars()
        .next()
        .map(|ch| ch.is_lowercase())
        .unwrap_or(false)
}

fn token_is_header_connector(token: &str) -> bool {
    matches!(
        token_alpha(token).as_str(),
        "a" | "an" | "and" | "for" | "in" | "of" | "on" | "the" | "to"
    )
}

fn page_marker_end(tokens: &[&str], start: usize) -> Option<usize> {
    let first = tokens.get(start)?.trim();
    if !first.starts_with('|') {
        return None;
    }
    let mut j = start + 1;
    let rest = first.trim_start_matches('|').trim();
    if !rest.is_empty() {
        let rest_alpha = token_alpha(rest);
        if rest_alpha == "page" {
            return Some(j);
        }
        if rest_alpha != "p" {
            return None;
        }
    } else {
        if j >= tokens.len() {
            return None;
        }
        let next_alpha = token_alpha(tokens[j]);
        if next_alpha == "page" {
            return Some(j + 1);
        }
        if next_alpha != "p" {
            return None;
        }
        j += 1;
    }
    for expected in ["a", "g", "e"] {
        if j >= tokens.len() || token_alpha(tokens[j]) != expected {
            return None;
        }
        j += 1;
    }
    Some(j)
}

/// Remove page furniture that survives PDF extraction in flattened chunks:
/// running headers/footers such as `12 | P a g e`, volume/issue labels, URL
/// fragments, and ISSN fragments. A page marker near the start of a chunk is
/// treated as a running header, so everything before it is dropped as well.
pub fn strip_common_page_furniture(text: &str) -> String {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::with_capacity(tokens.len());
    let mut i = 0usize;
    while i < tokens.len() {
        if let Some(after_marker) = page_marker_end(&tokens, i) {
            let early = out.iter().map(|token| token.chars().count() + 1).sum::<usize>() <= 240;
            if early {
                out.clear();
                let scan_end = (after_marker + 32).min(tokens.len());
                let mut last_link = None;
                let mut j = after_marker;
                while j < scan_end {
                    if token_is_link(tokens[j]) {
                        last_link = Some(j);
                        j += 1;
                        continue;
                    }
                    if token_is_dash(tokens[j])
                        || token_is_number(tokens[j])
                        || tokens[j].trim() == "|"
                        || token_alpha(tokens[j]) == "issn"
                    {
                        j += 1;
                        continue;
                    }
                    if token_starts_lowercase(tokens[j])
                        && !token_is_header_connector(tokens[j])
                    {
                        break;
                    }
                    j += 1;
                }
                if let Some(last_link) = last_link {
                    i = last_link + 1;
                    continue;
                }
            } else if out
                .last()
                .map(|token| token_is_number(token))
                .unwrap_or(false)
            {
                out.pop();
            }
            i = after_marker;
            continue;
        }

        if token_alpha(tokens[i]) == "vol" {
            let mut j = i + 1;
            if j < tokens.len() && token_is_number(tokens[j]) {
                j += 1;
                if j < tokens.len()
                    && token_alpha(tokens[j]) == "no"
                    && j + 1 < tokens.len()
                    && token_is_number(tokens[j + 1])
                {
                    j += 2;
                }
                if j < tokens.len() && tokens[j].trim() == "." {
                    j += 1;
                }
                i = j;
                continue;
            }
        }

        if i + 3 < tokens.len()
            && token_is_month(tokens[i])
            && token_is_dash(tokens[i + 1])
            && token_is_month(tokens[i + 2])
            && token_is_year(tokens[i + 3])
        {
            i += 4;
            continue;
        }

        if token_alpha(tokens[i]) == "issn" {
            i += 1;
            while i < tokens.len()
                && (token_is_number(tokens[i])
                    || token_is_dash(tokens[i])
                    || tokens[i].trim() == "|")
            {
                i += 1;
            }
            continue;
        }

        let url_token = tokens[i].trim_matches(|ch: char| ch.is_ascii_punctuation());
        let lower = url_token.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
            || lower.starts_with("doi.org/")
        {
            i += 1;
            continue;
        }

        out.push(tokens[i]);
        i += 1;
    }
    out.join(" ")
}

fn looks_like_page_furniture(line: &str) -> bool {
    let lower = line.to_lowercase();
    if lower.contains("| p a g e") || lower.contains("| page") {
        return true;
    }
    lower.split_whitespace().any(|token| {
        let alpha = token_alpha(token);
        let url_token = token
            .trim_matches(|ch: char| ch.is_ascii_punctuation())
            .to_ascii_lowercase();
        alpha == "vol"
            || alpha == "issn"
            || url_token.starts_with("http://")
            || url_token.starts_with("https://")
            || url_token.starts_with("www.")
            || url_token.starts_with("doi.org/")
    })
}

fn page_furniture_key(line: &str) -> Option<String> {
    let normalized = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() < 8 {
        return None;
    }
    let lower = normalized.to_lowercase();
    if !looks_like_page_furniture(&lower) {
        return Some(lower);
    }
    Some(
        lower
            .chars()
            .map(|ch| if ch.is_numeric() { '#' } else { ch })
            .collect(),
    )
}

fn repeated_page_lines(pages: &[PageChunk]) -> HashSet<String> {
    let non_empty_pages = pages
        .iter()
        .filter(|page| !page.markdown.trim().is_empty())
        .count();
    if non_empty_pages < 2 {
        return HashSet::new();
    }
    let threshold = ((non_empty_pages + 1) / 2).max(2);
    let mut counts: HashMap<String, usize> = HashMap::new();
    for page in pages {
        if page.markdown.trim().is_empty() {
            continue;
        }
        let mut seen = HashSet::new();
        for line in page.markdown.lines() {
            if let Some(key) = page_furniture_key(line) {
                if seen.insert(key.clone()) {
                    *counts.entry(key).or_insert(0) += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count >= threshold)
        .map(|(key, _)| key)
        .collect()
}

/// Split each page's Markdown into word-based chunks of about 600 words with a
/// 75-word overlap. Chunks never span page boundaries and keep their page.
/// Running headers/footers repeated on at least half of the pages are removed
/// before words are counted.
pub fn chunk_pages(pages: &[PageChunk]) -> Vec<ChunkDraft> {
    let mut chunks = Vec::new();
    let mut chunk_index = 0i64;
    let repeated = repeated_page_lines(pages);
    for page in pages {
        let body = page
            .markdown
            .lines()
            .filter(|line| {
                page_furniture_key(line)
                    .map(|key| !repeated.contains(&key))
                    .unwrap_or(true)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let body = strip_common_page_furniture(&body);
        let words: Vec<&str> = body.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let mut start = 0usize;
        loop {
            let end = (start + MAX_CHUNK_WORDS).min(words.len());
            chunks.push(ChunkDraft {
                page: Some(page.page),
                chunk_index,
                text: words[start..end].join(" "),
                is_abstract: false,
            });
            chunk_index += 1;
            if end == words.len() {
                break;
            }
            let next = end.saturating_sub(CHUNK_OVERLAP_WORDS);
            if next <= start {
                break;
            }
            start = next;
        }
    }
    chunks
}

/// Split a Markdown document with page markers into page chunks, preserving
/// each page's number and never letting a chunk cross a page boundary.
pub fn chunk_markdown(markdown: &str) -> Vec<ChunkDraft> {
    chunk_pages(&split_markdown_pages(markdown))
}

fn drafts_to_new_chunks(drafts: &[ChunkDraft]) -> Vec<NewChunk> {
    drafts
        .iter()
        .map(|draft| NewChunk {
            page: draft.page,
            chunk_index: draft.chunk_index,
            text: draft.text.clone(),
            is_abstract: draft.is_abstract,
        })
        .collect()
}

async fn download_pdf_temp(
    http: &reqwest::Client,
    pdf_dir: &Path,
    url: &str,
) -> Result<(PathBuf, String), AppError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| AppError::BadRequest(format!("URL PDF tidak valid: {url}")))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::BadRequest(format!(
            "URL PDF harus http atau https: {url}"
        )));
    }
    tokio::fs::create_dir_all(&pdf_dir).await?;
    let temp_path = pdf_dir.join(format!("download-{}.part", Uuid::new_v4()));

    let result: Result<(), AppError> = async {
        let response = http
            .get(parsed)
            .send()
            .await
            .map_err(|err| AppError::External(format!("gagal mengunduh PDF: {err}")))?;
        let status = response.status();
        if !status.is_success() {
            return Err(AppError::External(format!(
                "gagal mengunduh PDF (HTTP {status})"
            )));
        }
        if let Some(length) = response.content_length()
            && length > MAX_PDF_BYTES
        {
            return Err(AppError::BadRequest(
                "PDF melebihi batas 50 MB".to_string(),
            ));
        }
        let mut file = tokio::fs::File::create(&temp_path).await?;
        let mut stream = response.bytes_stream();
        let mut total: u64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk =
                chunk.map_err(|err| AppError::External(format!("unduhan PDF terputus: {err}")))?;
            total = total.saturating_add(chunk.len() as u64);
            if total > MAX_PDF_BYTES {
                return Err(AppError::BadRequest(
                    "PDF melebihi batas 50 MB".to_string(),
                ));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        drop(file);
        let mut header = [0u8; 5];
        let mut probe = tokio::fs::File::open(&temp_path).await?;
        let read = probe.read(&mut header).await?;
        if read < 5 || !is_pdf_header(&header[..read]) {
            return Err(AppError::BadRequest(
                "isi yang diunduh bukan file PDF".to_string(),
            ));
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    let hash = sha256_file(&temp_path).await?;
    Ok((temp_path, hash))
}

async fn choose_named_pdf_path(
    dir: &Path,
    file_name: &str,
    hash: &str,
) -> Result<PathBuf, AppError> {
    let desired = dir.join(file_name);
    if !tokio::fs::try_exists(&desired).await? {
        return Ok(desired);
    }
    if sha256_file(&desired).await.ok().as_deref() == Some(hash) {
        return Ok(desired);
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("paper");
    Ok(dir.join(format!("{stem}-{}.pdf", &hash[..8])))
}

/// Download a PDF stream to a metadata-based filename inside `dir`, enforcing
/// the 50 MB limit and `%PDF` signature check. Existing files are never
/// overwritten when their content differs.
pub async fn download_pdf_named(
    http: &reqwest::Client,
    dir: &Path,
    file_name: &str,
    url: &str,
) -> Result<(PathBuf, String), AppError> {
    let (temp_path, hash) = download_pdf_temp(http, dir, url).await?;
    let final_path = choose_named_pdf_path(dir, file_name, &hash).await?;
    if tokio::fs::try_exists(&final_path).await? {
        let _ = tokio::fs::remove_file(&temp_path).await;
    } else if let Err(err) = tokio::fs::rename(&temp_path, &final_path).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(AppError::Io(err));
    }
    Ok((final_path, hash))
}

/// Download a PDF stream into `DATA_DIR/pdfs/<sha256>.pdf`, enforcing the
/// 50 MB limit and `%PDF` signature check.
#[allow(dead_code)] // Legacy path, still used by tests/older installs.
pub async fn download_pdf(
    http: &reqwest::Client,
    data_dir: &Path,
    url: &str,
) -> Result<(PathBuf, String), AppError> {
    let pdf_dir = data_dir.join("pdfs");
    let (temp_path, hash) = download_pdf_temp(http, &pdf_dir, url).await?;
    let final_path = pdf_dir.join(format!("{hash}.pdf"));
    if final_path.exists() {
        let _ = tokio::fs::remove_file(&temp_path).await;
    } else if let Err(err) = tokio::fs::rename(&temp_path, &final_path).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(AppError::Io(err));
    }
    Ok((final_path, hash))
}

/// Run `scripts/pdf_to_md.py` with a timeout. Tests can construct a mock
/// converter with fixed pages instead of spawning Python.
#[derive(Clone)]
pub struct PdfConverter {
    python_bin: String,
    script_path: PathBuf,
    #[cfg(test)]
    mock_pages: Option<Vec<PageChunk>>,
}

impl PdfConverter {
    pub fn new(python_bin: impl Into<String>) -> Self {
        let script_path = crate::paths::resolve_pdf_script();
        Self {
            python_bin: python_bin.into(),
            script_path,
            #[cfg(test)]
            mock_pages: None,
        }
    }

    #[cfg(test)]
    pub fn mock(pages: Vec<PageChunk>) -> Self {
        Self {
            python_bin: "python".to_string(),
            script_path: PathBuf::from("scripts/pdf_to_md.py"),
            mock_pages: Some(pages),
        }
    }

    pub async fn convert(&self, pdf_path: &Path) -> Result<Vec<PageChunk>, AppError> {
        #[cfg(test)]
        if let Some(pages) = &self.mock_pages {
            return Ok(pages.clone());
        }
        let native_path = pdf_path.to_path_buf();
        let native = tokio::task::spawn_blocking(move || extract_pdf_pages(&native_path))
            .await
            .map_err(|err| AppError::Internal(format!("worker ekstraksi PDF gagal: {err}")))?;
        let native_error = match native {
            Ok(pages) if pages.iter().any(|page| !page.markdown.trim().is_empty()) => {
                return Ok(pages);
            }
            Ok(_) => None,
            Err(error) => Some(error.to_string()),
        };
        if !self.script_path.exists() {
            return match native_error {
                Some(error) => Err(AppError::External(format!(
                    "ekstraksi PDF native gagal dan fallback Python tidak tersedia: {error}"
                ))),
                None => Ok(Vec::new()),
            };
        }
        let command = tokio::process::Command::new(&self.python_bin)
            .arg(&self.script_path)
            .arg(pdf_path)
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(CONVERT_TIMEOUT, command)
            .await
            .map_err(|_| AppError::External("konversi PDF melebihi batas waktu".to_string()))?
            .map_err(|err| {
                AppError::Config(format!(
                    "Python '{}' tidak dapat dijalankan untuk konversi PDF: {err}",
                    self.python_bin
                ))
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AppError::External(format!(
                "konverter PDF gagal: {}",
                truncate_chars(stderr.trim(), 400)
            )));
        }
        let stdout = String::from_utf8(output.stdout).map_err(|err| {
            AppError::InvalidResponse(format!("output konverter PDF bukan UTF-8: {err}"))
        })?;
        let pages: Vec<PageChunk> = serde_json::from_str(&stdout).map_err(|err| {
            AppError::InvalidResponse(format!("output konverter PDF bukan JSON yang valid: {err}"))
        })?;
        Ok(pages)
    }
}

fn extract_pdf_pages(pdf_path: &Path) -> Result<Vec<PageChunk>, AppError> {
    let mut document = lopdf::Document::load(pdf_path)
        .map_err(|err| AppError::InvalidResponse(format!("PDF tidak dapat dibaca: {err}")))?;
    repair_tounicode_cmaps(&mut document);
    document
        .get_pages()
        .keys()
        .map(|page_number| {
            let markdown = document
                .extract_text(&[*page_number])
                .map_err(|err| {
                    AppError::InvalidResponse(format!(
                        "teks PDF halaman {page_number} tidak dapat diekstrak: {err}"
                    ))
                })?;
            Ok(PageChunk {
                page: *page_number as i32,
                markdown,
            })
        })
        .collect()
}

/// Some PDF generators emit the invalid operator name `difineresource` instead
/// of `defineresource` in the trailer of their ToUnicode CMaps. `lopdf`'s CMap
/// parser is strict, so the font encoding fails and the whole page becomes
/// unreadable. Normalize that typo in every ToUnicode stream before extracting.
fn repair_tounicode_cmaps(document: &mut lopdf::Document) {
    let stream_ids: Vec<lopdf::ObjectId> = document
        .objects
        .iter()
        .filter_map(|(id, object)| {
            let dict = object.as_dict().ok()?;
            match dict.get(b"ToUnicode").ok()? {
                lopdf::Object::Reference(target) => Some(*target),
                // Defensive: a direct stream cannot normally appear here, but
                // handle it if a malformed document embeds one.
                lopdf::Object::Stream(_) => Some(*id),
                _ => None,
            }
        })
        .collect();
    for id in stream_ids {
        let Ok(lopdf::Object::Stream(stream)) = document.get_object_mut(id) else {
            continue;
        };
        let Ok(mut content) = stream.get_plain_content() else {
            continue;
        };
        if replace_bytes_in_place(&mut content, b"difineresource", b"defineresource") {
            stream.set_plain_content(content);
        }
    }
}

fn replace_bytes_in_place(data: &mut [u8], from: &[u8], to: &[u8]) -> bool {
    debug_assert_eq!(from.len(), to.len());
    if from.is_empty() || from.len() != to.len() || data.len() < from.len() {
        return false;
    }
    let mut changed = false;
    let mut index = 0;
    while index + from.len() <= data.len() {
        if &data[index..index + from.len()] == from {
            data[index..index + to.len()].copy_from_slice(to);
            changed = true;
            index += from.len();
        } else {
            index += 1;
        }
    }
    changed
}

fn ensure_not_scanned(pages: &[PageChunk]) -> Result<(), AppError> {
    if pages.is_empty() || pages.iter().all(|page| page.markdown.trim().is_empty()) {
        return Err(AppError::BadRequest(
            "PDF tampak hasil pindai tanpa teks; OCR tidak tersedia pada versi ini".to_string(),
        ));
    }
    Ok(())
}

async fn vectors_for_chunks(
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    file_hash: &str,
    chunks: &[NewChunk],
    model: &str,
) -> Result<(Vec<Vec<f32>>, String), AppError> {
    let stored = store::load_file_vectors(pool, file_hash, model).await?;
    let mut by_index: HashMap<i64, Vec<f32>> = HashMap::new();
    for (index, vector) in stored {
        by_index.entry(index).or_insert(vector);
    }
    if !chunks.is_empty()
        && chunks
            .iter()
            .all(|chunk| by_index.contains_key(&chunk.chunk_index))
    {
        return Ok((
            chunks
                .iter()
                .filter_map(|chunk| by_index.get(&chunk.chunk_index).cloned())
                .collect(),
            model.to_string(),
        ));
    }
    let texts: Vec<String> = chunks.iter().map(|chunk| chunk.text.clone()).collect();
    let output = embed.embed_passages_with_model(&texts).await?;
    Ok((output.vectors, output.model))
}

/// Persist an uploaded PDF under `DATA_DIR/pdfs/<sha256>.pdf` after checking
/// the 50 MB limit and `%PDF` signature.
#[allow(dead_code)] // Dipakai endpoint upload mulai M7.
pub async fn save_pdf_bytes(
    data_dir: &Path,
    bytes: &[u8],
) -> Result<(PathBuf, String), AppError> {
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(AppError::BadRequest(
            "PDF melebihi batas 50 MB".to_string(),
        ));
    }
    if !is_pdf_header(bytes) {
        return Err(AppError::BadRequest(
            "isi yang diunggah bukan file PDF".to_string(),
        ));
    }
    let pdf_dir = data_dir.join("pdfs");
    tokio::fs::create_dir_all(&pdf_dir).await?;
    let hash = sha256_hex(bytes);
    let final_path = pdf_dir.join(format!("{hash}.pdf"));
    if !final_path.exists() {
        tokio::fs::write(&final_path, bytes).await?;
    }
    Ok((final_path, hash))
}

/// Save uploaded PDF bytes to a metadata-based filename inside `dir`.
pub async fn save_pdf_bytes_named(
    dir: &Path,
    file_name: &str,
    bytes: &[u8],
) -> Result<(PathBuf, String), AppError> {
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(AppError::BadRequest(
            "PDF melebihi batas 50 MB".to_string(),
        ));
    }
    if !is_pdf_header(bytes) {
        return Err(AppError::BadRequest(
            "isi yang diunggah bukan file PDF".to_string(),
        ));
    }
    tokio::fs::create_dir_all(dir).await?;
    let hash = sha256_hex(bytes);
    let final_path = choose_named_pdf_path(dir, file_name, &hash).await?;
    if !tokio::fs::try_exists(&final_path).await? {
        tokio::fs::write(&final_path, bytes).await?;
    }
    Ok((final_path, hash))
}

async fn ingest_stored_pdf(
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    converter: &PdfConverter,
    paper: &mut Paper,
    path: &Path,
    hash: String,
) -> Result<IngestResult, AppError> {
    let paper_id = paper
        .id
        .clone()
        .ok_or_else(|| AppError::BadRequest("paper tanpa id".to_string()))?;
    let current_model = embed.resolve_model().await?;
    if paper.file_hash.as_deref() == Some(hash.as_str())
        && store::paper_ingested(pool, &paper_id, &current_model).await?
    {
        return Ok(IngestResult {
            file_hash: hash,
            chunk_count: 0,
            used_abstract: false,
        });
    }
    let pages = converter.convert(path).await?;
    ensure_not_scanned(&pages)?;
    let markdown = markdown_document(&pages);
    let drafts = chunk_markdown(&markdown);
    if drafts.is_empty() {
        return Err(AppError::BadRequest(
            "tidak ada teks yang dapat dipecah menjadi chunk".to_string(),
        ));
    }
    let chunks = drafts_to_new_chunks(&drafts);
    let (vectors, used_model) = vectors_for_chunks(pool, embed, &hash, &chunks, &current_model).await?;
    if vectors.len() != chunks.len() {
        return Err(AppError::InvalidResponse(format!(
            "jumlah vektor {} tidak cocok dengan jumlah chunk {}",
            vectors.len(),
            chunks.len()
        )));
    }
    paper.file_hash = Some(hash.clone());
    paper.abstract_only = false;
    store::save_paper_chunks(pool, paper, &hash, &used_model, &chunks, &vectors).await?;
    Ok(IngestResult {
        file_hash: hash,
        chunk_count: chunks.len(),
        used_abstract: false,
    })
}

/// Ingest a PDF URL for `paper`: download, convert, chunk, embed, persist.
#[allow(dead_code)] // Legacy DATA_DIR/pdfs path.
pub async fn ingest_pdf_url(
    http: &reqwest::Client,
    data_dir: &Path,
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    converter: &PdfConverter,
    paper: &mut Paper,
    url: &str,
) -> Result<IngestResult, AppError> {
    let (path, hash) = download_pdf(http, data_dir, url).await?;
    ingest_stored_pdf(pool, embed, converter, paper, &path, hash).await
}

/// Ingest a PDF URL into the workspace collection folder and record its
/// relative path on the paper.
#[allow(clippy::too_many_arguments)]
pub async fn ingest_pdf_url_into_workspace(
    http: &reqwest::Client,
    workspace_root: &Path,
    collection_name: &str,
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    converter: &PdfConverter,
    paper: &mut Paper,
    url: &str,
) -> Result<IngestResult, AppError> {
    let dir = workspace::ensure_collection_dir(workspace_root, collection_name).await?;
    let file_name = workspace::document_filename(paper.year, &paper.authors, &paper.title);
    let (path, hash) = download_pdf_named(http, &dir, &file_name, url).await?;
    paper.pdf_rel_path = Some(workspace::relative_path(workspace_root, &path)?);
    ingest_stored_pdf(pool, embed, converter, paper, &path, hash).await
}

/// Ingest a user-uploaded PDF for `paper`, using the same conversion, chunking,
/// embedding, and caching path as downloaded PDFs.
#[allow(dead_code)] // Dipakai endpoint upload mulai M7.
pub async fn ingest_pdf_bytes(
    data_dir: &Path,
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    converter: &PdfConverter,
    paper: &mut Paper,
    bytes: &[u8],
) -> Result<IngestResult, AppError> {
    let (path, hash) = save_pdf_bytes(data_dir, bytes).await?;
    ingest_stored_pdf(pool, embed, converter, paper, &path, hash).await
}

/// Ingest user-uploaded PDF bytes into the workspace collection folder.
#[allow(clippy::too_many_arguments)]
pub async fn ingest_pdf_bytes_into_workspace(
    workspace_root: &Path,
    collection_name: &str,
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    converter: &PdfConverter,
    paper: &mut Paper,
    bytes: &[u8],
) -> Result<IngestResult, AppError> {
    let dir = workspace::ensure_collection_dir(workspace_root, collection_name).await?;
    let file_name = workspace::document_filename(paper.year, &paper.authors, &paper.title);
    let (path, hash) = save_pdf_bytes_named(&dir, &file_name, bytes).await?;
    paper.pdf_rel_path = Some(workspace::relative_path(workspace_root, &path)?);
    ingest_stored_pdf(pool, embed, converter, paper, &path, hash).await
}

/// Ingest the metadata-only representation of `paper`: embed the title plus
/// abstract (or the title alone when no abstract exists) as one abstract chunk.
pub async fn ingest_abstract(
    pool: &SqlitePool,
    embed: &EmbeddingClient,
    paper: &mut Paper,
) -> Result<IngestResult, AppError> {
    let paper_id = paper
        .id
        .clone()
        .ok_or_else(|| AppError::BadRequest("paper tanpa id".to_string()))?;
    let abstract_text = paper
        .abstract_text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or_default()
        .to_string();
    let title = paper.title.trim();
    let text = match (title.is_empty(), abstract_text.is_empty()) {
        (true, true) => {
            return Err(AppError::BadRequest(
                "paper tidak memiliki judul maupun abstrak untuk diindeks".to_string(),
            ));
        }
        (false, true) => title.to_string(),
        (true, false) => abstract_text,
        (false, false) => format!("{title}\n\n{abstract_text}"),
    };
    let hash = sha256_hex(text.as_bytes());
    let current_model = embed.resolve_model().await?;
    if paper.file_hash.as_deref() == Some(hash.as_str())
        && store::paper_ingested(pool, &paper_id, &current_model).await?
    {
        return Ok(IngestResult {
            file_hash: hash,
            chunk_count: 0,
            used_abstract: true,
        });
    }
    let chunks = vec![NewChunk {
        page: Some(0),
        chunk_index: 0,
        text,
        is_abstract: true,
    }];
    let (vectors, used_model) = vectors_for_chunks(pool, embed, &hash, &chunks, &current_model).await?;
    paper.file_hash = Some(hash.clone());
    paper.abstract_only = true;
    store::save_paper_chunks(pool, paper, &hash, &used_model, &chunks, &vectors).await?;
    Ok(IngestResult {
        file_hash: hash,
        chunk_count: 1,
        used_abstract: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_stay_within_pages_with_overlap_and_unicode() {
        let page_one: Vec<String> = (0..700).map(|i| format!("kata{i}")).collect();
        let page_two: Vec<String> = (0..650).map(|i| format!("é中文{i}")).collect();
        let pages = vec![
            PageChunk {
                page: 1,
                markdown: page_one.join(" "),
            },
            PageChunk {
                page: 2,
                markdown: page_two.join(" "),
            },
        ];
        let chunks = chunk_pages(&pages);
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].page, Some(1));
        assert_eq!(chunks[0].text.split_whitespace().count(), 600);
        let first_words: Vec<&str> = chunks[0].text.split_whitespace().collect();
        let second_words: Vec<&str> = chunks[1].text.split_whitespace().collect();
        assert_eq!(second_words.len(), 175);
        assert_eq!(first_words[525], second_words[0]);
        assert_eq!(second_words[0], "kata525");
        assert_eq!(chunks[2].page, Some(2));
        assert!(chunks[2].text.starts_with("é中文0"));
        assert!(chunks[3].text.contains("é中文"));
        assert!(chunks.windows(2).all(|pair| pair[0].chunk_index + 1 == pair[1].chunk_index));
    }

    #[test]
    fn empty_pages_are_skipped_and_short_pages_are_one_chunk() {
        let pages = vec![
            PageChunk {
                page: 1,
                markdown: "   ".to_string(),
            },
            PageChunk {
                page: 2,
                markdown: "satu dua tiga".to_string(),
            },
        ];
        let chunks = chunk_pages(&pages);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].page, Some(2));
        assert_eq!(chunks[0].text, "satu dua tiga");
    }

    #[test]
    fn repeated_page_furniture_is_removed_before_chunking() {
        let pages = (1..=4)
            .map(|page| PageChunk {
                page,
                markdown: format!("Jurnal Uji {page} | P a g e\nIsi unik halaman {page}."),
            })
            .collect::<Vec<_>>();
        let chunks = chunk_pages(&pages);
        assert!(chunks.iter().all(|chunk| !chunk.text.contains("Jurnal Uji")));
        assert!(chunks
            .iter()
            .any(|chunk| chunk.text.contains("Isi unik halaman 1.")));
    }

    #[test]
    fn page_furniture_patterns_are_removed_from_chunks() {
        let text = "Vol. 05 No. 01 . Jan - March 2026 Advance Social Science Archive Journal 1385 | P a g e businesses viewed corruption. See https://doi.org/10.1/x";
        let cleaned = strip_common_page_furniture(text);
        assert!(cleaned.starts_with("businesses viewed corruption."));
        assert!(!cleaned.contains("P a g e"));
        assert!(!cleaned.contains("Vol."));
        assert!(!cleaned.contains("Jan - March"));
        assert!(!cleaned.contains("https://"));
    }

    #[test]
    fn pdf_header_and_hash_helpers_are_stable() {
        assert!(is_pdf_header(b"%PDF-1.7"));
        assert!(!is_pdf_header(b"<html>"));
        assert_eq!(sha256_hex(b"abc").len(), 64);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn bytes_are_replaced_in_place() {
        let mut data = b"a difineresource b difineresource".to_vec();
        assert!(replace_bytes_in_place(
            &mut data,
            b"difineresource",
            b"defineresource"
        ));
        assert_eq!(data, b"a defineresource b defineresource");
        assert!(!replace_bytes_in_place(
            &mut data,
            b"difineresource",
            b"defineresource"
        ));
    }

    #[test]
    fn pdf_pages_with_typo_in_tounicode_cmap_are_still_extracted() {
        use lopdf::content::{Content, Operation};
        use lopdf::{Document, Object, Stream, dictionary};

        let cmap = b"/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
/CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> def
/CMapName /Adobe-Identity-UCS def
/CMapType 2 def
1 begincodespacerange
<00> <FF>
endcodespacerange
4 beginbfchar
<48> <0048>
<65> <0065>
<6C> <006C>
<6F> <006F>
endbfchar
endcmap
CMapName currentdict /CMap difineresource pop
end
end
"
        .to_vec();

        let mut document = Document::with_version("1.5");
        let pages_id = document.new_object_id();
        let cmap_id = document.add_object(Stream::new(dictionary! {}, cmap));
        let font_id = document.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Courier",
            "ToUnicode" => Object::Reference(cmap_id),
        });
        let resources_id = document.add_object(dictionary! {
            "Font" => dictionary! {
                "F1" => font_id,
            },
        });
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![10.into(), 10.into()]),
                Operation::new("Tj", vec![Object::string_literal("Hello")]),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = document.add_object(Stream::new(
            dictionary! {},
            content.encode().unwrap(),
        ));
        let page_id = document.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        });
        document.objects.insert(
            pages_id,
            dictionary! {
                "Type" => "Pages",
                "Kids" => vec![Object::Reference(page_id)],
                "Count" => 1,
            }
            .into(),
        );
        let catalog_id = document.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        document.trailer.set("Root", catalog_id);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cmap-typo.pdf");
        document.save(&path).unwrap();

        let pages = extract_pdf_pages(&path).unwrap();
        assert_eq!(pages.len(), 1);
        assert!(
            pages[0].markdown.contains("Hello"),
            "teks hasil ekstraksi: {:?}",
            pages[0].markdown
        );
    }

    #[test]
    fn markdown_document_has_page_markers_and_chunks_keep_page_numbers() {
        let pages = vec![
            PageChunk {
                page: 1,
                markdown: "  # Judul  \n\n\n\nParagraf satu.   ".to_string(),
            },
            PageChunk {
                page: 2,
                markdown: "Paragraf dua.\n\n### Subjudul".to_string(),
            },
        ];
        let markdown = markdown_document(&pages);
        assert!(markdown.contains("<!-- page: 1 -->"));
        assert!(markdown.contains("<!-- page: 2 -->"));
        assert!(!markdown.contains("   \n"));
        let round_trip = split_markdown_pages(&markdown);
        assert_eq!(round_trip.len(), 2);
        assert_eq!(round_trip[0].page, 1);
        assert_eq!(round_trip[1].page, 2);
        assert!(round_trip[0].markdown.contains("# Judul"));
        assert!(round_trip[1].markdown.contains("### Subjudul"));
        let drafts = chunk_markdown(&markdown);
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].page, Some(1));
        assert_eq!(drafts[1].page, Some(2));
        assert!(!drafts[0].text.contains("<!-- page"));
    }

    #[test]
    fn empty_markdown_produces_no_chunks() {
        assert!(markdown_document(&[]).is_empty());
        assert!(chunk_markdown("").is_empty());
        assert!(chunk_markdown("<!-- page: 1 -->\n\n").is_empty());
    }

    #[test]
    fn scanned_pdf_is_rejected_clearly() {
        let pages = vec![PageChunk {
            page: 1,
            markdown: "  \n ".to_string(),
        }];
        let err = ensure_not_scanned(&pages).unwrap_err().to_string();
        assert!(err.contains("pindai"));
        assert!(err.contains("OCR"));
    }

    #[tokio::test]
    async fn empty_pdf_ingestion_fails_with_clear_status_without_embedding() {
        let Some(pool) = crate::db::test_pool().await.ok() else {
            return;
        };
        let embed = EmbeddingClient::with_api_keys(
            "http://127.0.0.1:1/v1",
            vec!["test-key".to_string()],
            "test-model",
        )
        .unwrap();
        let converter = PdfConverter::mock(vec![PageChunk {
            page: 1,
            markdown: " \n ".to_string(),
        }]);
        let mut paper = Paper {
            id: Some(format!("empty-{}", Uuid::new_v4())),
            title: "PDF kosong".to_string(),
            ..Paper::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kosong.pdf");
        tokio::fs::write(&path, b"%PDF-1.7\n").await.unwrap();
        let err = ingest_stored_pdf(&pool, &embed, &converter, &mut paper, &path, "hash".to_string())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("pindai"));
        assert!(err.contains("OCR"));
        pool.close().await;
    }

    #[tokio::test]
    async fn download_streams_to_hash_named_file_and_rejects_bad_input() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let body = b"%PDF-1.7\nisi uji".to_vec();
        Mock::given(method("GET"))
            .and(path("/ok.pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/bad.pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"<html>"))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        let url = format!("{}/ok.pdf", server.uri());
        let (stored_path, hash) = download_pdf(&http, dir.path(), &url).await.unwrap();
        assert_eq!(hash, sha256_hex(&body));
        assert_eq!(
            stored_path.file_name().and_then(|name| name.to_str()),
            Some(format!("{hash}.pdf").as_str())
        );
        assert_eq!(tokio::fs::read(&stored_path).await.unwrap(), body);

        let bad = format!("{}/bad.pdf", server.uri());
        let err = download_pdf(&http, dir.path(), &bad)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("bukan file PDF"));
        let err = download_pdf(&http, dir.path(), "file:///etc/passwd")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("http atau https"));
    }

    #[tokio::test]
    async fn uploaded_pdf_bytes_are_validated_and_stored_by_hash() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"%PDF-1.7\nunggahan".to_vec();
        let (path, hash) = save_pdf_bytes(dir.path(), &bytes).await.unwrap();
        assert_eq!(hash, sha256_hex(&bytes));
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some(format!("{hash}.pdf").as_str())
        );
        assert_eq!(tokio::fs::read(&path).await.unwrap(), bytes);
        let err = save_pdf_bytes(dir.path(), b"bukan pdf")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("bukan file PDF"));
    }
}

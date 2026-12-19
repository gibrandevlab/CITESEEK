// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Local, redacted JSONL error log and the anti-spam notification queue.
//!
//! Nothing in this module ever sends data off the machine.
use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::models::Source;
use crate::source_error::ErrorKind;

pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
/// Active log plus four rotated files = 5 files x 1 MB.
pub const MAX_LOG_FILES: usize = 5;
pub const NOTICE_COOLDOWN: Duration = Duration::from_secs(300);
const LOG_FILE_NAME: &str = "sources.log";

static LOG_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);
static VERBOSE: AtomicBool = AtomicBool::new(false);
static SECRETS: RwLock<Vec<String>> = RwLock::new(Vec::new());
static WRITE_LOCK: Mutex<()> = Mutex::new(());
static NOTICE_STATE: LazyLock<Mutex<NoticeState>> = LazyLock::new(|| {
    Mutex::new(NoticeState {
        last_sent: HashMap::new(),
        pending: VecDeque::new(),
    })
});

struct NoticeState {
    last_sent: HashMap<(String, String), Instant>,
    pending: VecDeque<Notice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceLogEntry {
    /// ISO 8601 UTC timestamp.
    pub timestamp: String,
    pub level: String,
    pub source: String,
    /// Endpoint without query string or credentials.
    pub endpoint: String,
    #[serde(rename = "error_type")]
    pub error_type: String,
    pub status: Option<u16>,
    pub retries: u32,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl SourceLogEntry {
    pub fn new(
        level: &str,
        source: Source,
        endpoint: impl Into<String>,
        error_type: ErrorKind,
        status: Option<u16>,
        retries: u32,
        duration: Duration,
    ) -> Self {
        Self {
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            level: level.to_string(),
            source: crate::source_config::source_display_name(source).to_string(),
            endpoint: sanitize_endpoint(&endpoint.into()),
            error_type: error_type.as_str().to_string(),
            status,
            retries,
            duration_ms: duration.as_millis() as u64,
            request_id: None,
            message: None,
        }
    }

    pub fn with_request_id(mut self, request_id: Option<String>) -> Self {
        self.request_id = request_id.map(|id| redact(&id, &[]));
        self
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        let message = message.into();
        self.message = Some(redact(&message, &[]));
        self
    }
}

/// Configure the directory used for the local log file.
pub fn init_log_dir(dir: impl Into<PathBuf>) {
    if let Ok(mut guard) = LOG_DIR.write() {
        *guard = Some(dir.into());
    }
}

pub fn log_dir() -> Option<PathBuf> {
    LOG_DIR.read().ok().and_then(|guard| guard.clone())
}

pub fn set_verbose(verbose: bool) {
    VERBOSE.store(verbose, Ordering::SeqCst);
}

pub fn verbose() -> bool {
    VERBOSE.load(Ordering::SeqCst)
}

/// Secrets (API keys, email) that must never be written to the log.
pub fn set_secrets<I, S>(secrets: I)
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut cleaned: Vec<String> = secrets
        .into_iter()
        .map(Into::into)
        .map(|value| value.trim().to_string())
        .filter(|value| value.len() >= 3)
        .collect();
    cleaned.sort();
    cleaned.dedup();
    if let Ok(mut guard) = SECRETS.write() {
        *guard = cleaned;
    }
}

fn current_secrets() -> Vec<String> {
    SECRETS
        .read()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

/// Strip query strings (and credentials) so only the endpoint path is logged.
pub fn sanitize_endpoint(raw: &str) -> String {
    let raw = raw.trim();
    let without_fragment = raw.split('#').next().unwrap_or(raw);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    // Drop userinfo from URLs such as https://user:pass@host/path.
    if let Some(scheme_end) = without_query.find("://") {
        let prefix = &without_query[..scheme_end + 3];
        let rest = &without_query[scheme_end + 3..];
        if let Some(at) = rest.find('@') {
            let slash = rest.find('/').unwrap_or(rest.len());
            if at < slash {
                return format!("{prefix}{}", &rest[at + 1..]);
            }
        }
    }
    without_query.to_string()
}

/// Replace the value portion of `name=value`, `name: value`, or
/// `"name":"value"` pairs for sensitive parameter names.
fn redact_named_values(input: &str, replacement: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < bytes.len() {
        let rest = &input[index..];
        let mut matched: Option<usize> = None;
        for name in [
            "api_key",
            "apikey",
            "api-key",
            "x-api-key",
            "access_token",
            "refresh_token",
            "token",
            "mailto",
            "email",
            "key",
        ] {
            if rest.len() < name.len() || !rest[..name.len()].eq_ignore_ascii_case(name) {
                continue;
            }
            if index > 0
                && input[..index]
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_alphanumeric())
            {
                continue;
            }
            let mut cursor = name.len();
            // Allow a closing quote after the name: "api_key":"..."
            let after = &rest[cursor..];
            let ws = after.len() - after.trim_start().len();
            cursor += ws;
            if after[ws..].starts_with('"') || after[ws..].starts_with('\'') {
                cursor += 1;
            }
            let after = &rest[cursor..];
            let ws = after.len() - after.trim_start().len();
            cursor += ws;
            if after[ws..].starts_with('=') || after[ws..].starts_with(':') {
                cursor += 1;
                matched = Some(cursor);
                break;
            }
        }
        if let Some(value_offset) = matched {
            out.push_str(&rest[..value_offset]);
            let value_rest = &rest[value_offset..];
            let trimmed = value_rest.trim_start();
            let leading_ws = value_rest.len() - trimmed.len();
            out.push_str(&value_rest[..leading_ws]);
            // Quoted value.
            if let Some(quote) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'') {
                out.push(quote);
                out.push_str(replacement);
                out.push(quote);
                let close = trimmed[1..]
                    .find(quote)
                    .unwrap_or(trimmed.len().saturating_sub(1));
                index += value_offset + leading_ws + close + 2;
            } else {
                let end = trimmed
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '&' | ',' | '}' | ']' | '"' | '\'')
                    })
                    .unwrap_or(trimmed.len());
                out.push_str(replacement);
                index += value_offset + leading_ws + end;
            }
            continue;
        }
        // Copy one UTF-8 character.
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// Redact bearer tokens and anything that looks like an email address.
fn redact_tokens_and_emails(input: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if ch.is_whitespace() {
            out.push(ch);
            continue;
        }
        // Collect a token up to whitespace or a delimiter.
        let start = index;
        let mut end = index + ch.len_utf8();
        let mut token = String::from(ch);
        while let Some((next_index, next_ch)) = chars.peek().copied() {
            if next_ch.is_whitespace()
                || matches!(next_ch, '"' | '\'' | ',' | '}' | ']' | ')' | '(' | ';')
            {
                break;
            }
            chars.next();
            token.push(next_ch);
            end = next_index + next_ch.len_utf8();
        }
        let _ = (start, end);
        if token.to_ascii_lowercase().starts_with("bearer") && token.len() > 6 {
            out.push_str("Bearer ");
            out.push_str(replacement);
            continue;
        }
        if looks_like_email(&token) {
            out.push_str(replacement);
        } else {
            // Token may still contain "Bearer" separated from the secret by a
            // quote or punctuation; handle that in the named-values pass.
            out.push_str(&token);
        }
    }
    out
}

fn looks_like_email(token: &str) -> bool {
    let token = token.trim_matches(|c: char| matches!(c, ':' | '.' | ';' | '<' | '>' | '"' | '\''));
    let Some(at) = token.find('@') else {
        return false;
    };
    let local = &token[..at];
    let domain = &token[at + 1..];
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !local.contains(' ')
        && domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Drop the credential part of any `Authorization: ...` header line.
fn redact_authorization_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for chunk in input.split_inclusive('\n') {
        let lower = chunk.to_ascii_lowercase();
        if let Some(pos) = lower.find("authorization") {
            let after = &chunk[pos..];
            if let Some(colon) = after.find(':') {
                let cut = pos + colon + 1;
                let rest_start = chunk[cut..]
                    .find('\n')
                    .map(|i| cut + i)
                    .unwrap_or(chunk.len());
                out.push_str(&chunk[..cut]);
                out.push_str(" [REDACTED]");
                if rest_start < chunk.len() {
                    out.push('\n');
                }
                continue;
            }
        }
        out.push_str(chunk);
    }
    out
}

/// Replace the token following any `Bearer` keyword.
fn redact_bearer_tokens(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if lower[index..].starts_with("bearer")
            && (index == 0 || !lower.as_bytes()[index - 1].is_ascii_alphanumeric())
        {
            let after_name = index + "bearer".len();
            let mut cursor = after_name;
            while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
                cursor += 1;
            }
            if cursor > after_name {
                out.push_str(&input[index..cursor]);
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && !matches!(bytes[cursor], b'"' | b'\'' | b',' | b'}' | b']' | b';')
                {
                    cursor += 1;
                }
                out.push_str("[REDACTED]");
                index = cursor;
                continue;
            }
        }
        let ch = input[index..].chars().next().unwrap();
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// Remove API keys, bearer tokens, Authorization headers, and email addresses.
pub fn redact(input: &str, secrets: &[String]) -> String {
    let mut out = input.to_string();
    for secret in secrets {
        let trimmed = secret.trim();
        if trimmed.len() >= 3 && out.contains(trimmed) {
            out = out.replace(trimmed, "[REDACTED]");
        }
    }
    // Authorization header lines and bearer tokens first, before the generic
    // name/value pass can leave the secret part behind.
    out = redact_authorization_lines(&out);
    out = redact_bearer_tokens(&out);
    out = redact_named_values(&out, "[REDACTED]");
    out = redact_tokens_and_emails(&out, "[REDACTED_EMAIL]");
    out
}

fn log_path() -> Option<PathBuf> {
    log_dir().map(|dir| dir.join(LOG_FILE_NAME))
}

fn rotate_if_needed(path: &Path) {
    let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if size < MAX_LOG_BYTES {
        return;
    }
    // sources.log.3 -> sources.log.4, ..., sources.log -> sources.log.1
    for index in (1..MAX_LOG_FILES - 1).rev() {
        let from = path.with_extension(format!("log.{index}"));
        let to = path.with_extension(format!("log.{}", index + 1));
        if from.exists() {
            let _ = fs::rename(&from, &to);
        }
    }
    let first = path.with_extension("log.1");
    let _ = fs::rename(path, &first);
}

/// Append one JSON line to the local log. DEBUG/INFO entries require verbose.
pub fn log_entry(entry: &SourceLogEntry) {
    let is_low_level = matches!(entry.level.as_str(), "DEBUG" | "INFO");
    if is_low_level && !verbose() {
        return;
    }
    let Some(path) = log_path() else {
        return;
    };
    let mut clean = entry.clone();
    let secrets = current_secrets();
    clean.endpoint = redact(&clean.endpoint, &secrets);
    if let Some(message) = &clean.message {
        clean.message = Some(redact(message, &secrets));
    }
    if let Some(request_id) = &clean.request_id {
        clean.request_id = Some(redact(request_id, &secrets));
    }
    let Ok(line) = serde_json::to_string(&clean) else {
        return;
    };
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    rotate_if_needed(&path);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

/// Read every log file (oldest first) as one redacted text blob for export.
pub fn export_logs() -> String {
    let Some(_dir) = log_dir() else {
        return String::new();
    };
    let Some(active) = log_path() else {
        return String::new();
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for index in (1..MAX_LOG_FILES).rev() {
        paths.push(active.with_extension(format!("log.{index}")));
    }
    paths.push(active);
    let secrets = current_secrets();
    let mut out = String::new();
    for path in paths {
        if let Ok(text) = fs::read_to_string(&path) {
            out.push_str(&redact(&text, &secrets));
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Notice {
    pub source: String,
    pub kind: String,
    pub severity: String,
    pub message: String,
}

/// Queue a notification for the UI unless the same (source, kind) pair was
/// already shown within the cooldown window.
pub fn push_notice(
    source: Source,
    kind: ErrorKind,
    severity: &str,
    message: impl Into<String>,
) -> bool {
    let key = (
        crate::source_config::source_display_name(source).to_string(),
        kind.as_str().to_string(),
    );
    let now = Instant::now();
    let mut state = NOTICE_STATE.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(last) = state.last_sent.get(&key)
        && now.duration_since(*last) < NOTICE_COOLDOWN
    {
        return false;
    }
    state.last_sent.insert(key.clone(), now);
    state.pending.push_back(Notice {
        source: key.0,
        kind: key.1,
        severity: severity.to_string(),
        message: message.into(),
    });
    // Never let the queue grow without bound if nobody is draining it.
    while state.pending.len() > 32 {
        state.pending.pop_front();
    }
    true
}

/// Take all queued notices (called by the search stream to emit UI events).
pub fn drain_notices() -> Vec<Notice> {
    let mut state = NOTICE_STATE.lock().unwrap_or_else(|err| err.into_inner());
    state.pending.drain(..).collect()
}

#[cfg(test)]
pub fn reset_notices_for_test() {
    let mut state = NOTICE_STATE.lock().unwrap_or_else(|err| err.into_inner());
    state.last_sent.clear();
    state.pending.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn redacts_api_keys_tokens_headers_and_emails() {
        let secrets = vec!["super-secret-key".to_string()];
        let input = concat!(
            "GET https://api.openalex.org/works?search=x&api_key=abcd1234&mailto=user@example.com ",
            "Authorization: Bearer topsecret\n",
            "{\"api_key\":\"json-key\",\"email\":\"person@example.org\"} ",
            "key=plain-key contact=super-secret-key"
        );
        let out = redact(input, &secrets);
        assert!(!out.contains("abcd1234"), "{out}");
        assert!(!out.contains("user@example.com"), "{out}");
        assert!(!out.contains("topsecret"), "{out}");
        assert!(!out.contains("json-key"), "{out}");
        assert!(!out.contains("person@example.org"), "{out}");
        assert!(!out.contains("plain-key"), "{out}");
        assert!(!out.contains("super-secret-key"), "{out}");
        assert!(out.contains("[REDACTED]"), "{out}");
    }

    #[test]
    fn sanitize_endpoint_drops_query_and_credentials() {
        assert_eq!(
            sanitize_endpoint("https://api.openalex.org/works?search=x&api_key=abc#frag"),
            "https://api.openalex.org/works"
        );
        assert_eq!(
            sanitize_endpoint("https://user:pass@example.org/path?x=1"),
            "https://example.org/path"
        );
    }

    #[test]
    fn log_entry_serializes_required_fields_and_rotates() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        init_log_dir(dir.path());
        set_verbose(false);
        set_secrets(vec!["secret-key".to_string()]);
        let entry = SourceLogEntry::new(
            "ERROR",
            Source::OpenAlex,
            "https://api.openalex.org/works?api_key=secret-key&search=rahasia",
            ErrorKind::QuotaExhausted,
            Some(429),
            2,
            Duration::from_millis(1234),
        )
        .with_request_id(Some("req-1".to_string()))
        .with_message("email user@example.com gagal");
        log_entry(&entry);
        let text = export_logs();
        assert!(text.contains("\"error_type\":\"QUOTA_EXHAUSTED\""));
        assert!(text.contains("\"status\":429"));
        assert!(text.contains("\"retries\":2"));
        assert!(text.contains("\"duration_ms\":1234"));
        assert!(text.contains("\"request_id\":\"req-1\""));
        assert!(text.contains("\"timestamp\":\"20"));
        assert!(!text.contains("secret-key"), "{text}");
        assert!(!text.contains("user@example.com"), "{text}");
        assert!(!text.contains("rahasia"), "{text}");
    }

    #[test]
    fn low_level_logs_require_verbose() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let dir = tempfile::tempdir().unwrap();
        init_log_dir(dir.path());
        set_verbose(false);
        let entry = SourceLogEntry::new(
            "DEBUG",
            Source::Doaj,
            "https://doaj.org/api/v4/search/articles/x",
            ErrorKind::BadRequest,
            None,
            0,
            Duration::from_millis(1),
        );
        log_entry(&entry);
        assert!(export_logs().is_empty());
        set_verbose(true);
        log_entry(&entry);
        assert!(!export_logs().is_empty());
        set_verbose(false);
    }

    #[test]
    fn notices_are_deduplicated_per_source_and_kind() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        reset_notices_for_test();
        assert!(push_notice(
            Source::SemanticScholar,
            ErrorKind::RateLimited,
            "warning",
            "sibuk"
        ));
        assert!(!push_notice(
            Source::SemanticScholar,
            ErrorKind::RateLimited,
            "warning",
            "sibuk lagi"
        ));
        // Different kind for the same source is still allowed.
        assert!(push_notice(
            Source::SemanticScholar,
            ErrorKind::ServerError,
            "warning",
            "server"
        ));
        let drained = drain_notices();
        assert_eq!(drained.len(), 2);
        assert!(drain_notices().is_empty());
    }
}

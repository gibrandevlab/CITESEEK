// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Per-provider advanced options (BYOK). Defaults equal the values that used to
//! be hardcoded in `embeddings.rs`, `llm.rs`, and `chat.rs`, so a provider with
//! `options_json = NULL` behaves exactly like before.
//!
//! This module is the single place that merges overrides over defaults and
//! clamps them into sane ranges.

use serde::{Deserialize, Serialize};

use crate::errors::AppError;

pub const DEFAULT_BATCH_SIZE: usize = 32;
pub const DEFAULT_EMBEDDING_CONCURRENCY: usize = 3;
pub const DEFAULT_EMBEDDING_TIMEOUT_SECS: u64 = 120;

pub const DEFAULT_CHAT_TOP_K: usize = 12;
pub const DEFAULT_CONTEXT_TOKEN_BUDGET: usize = 32_000;
pub const DEFAULT_LLM_TIMEOUT_SECS: u64 = 180;

pub const MIN_BATCH_SIZE: usize = 1;
pub const MAX_BATCH_SIZE: usize = 256;
pub const MIN_CONCURRENCY: usize = 1;
pub const MAX_CONCURRENCY: usize = 16;
pub const MIN_TIMEOUT_SECS: u64 = 1;
pub const MAX_TIMEOUT_SECS: u64 = 600;
pub const MAX_PREFIX_CHARS: usize = 200;

pub const MIN_CHAT_TOP_K: usize = 1;
pub const MAX_CHAT_TOP_K: usize = 50;
pub const MIN_CONTEXT_TOKEN_BUDGET: usize = 256;
pub const MAX_CONTEXT_TOKEN_BUDGET: usize = 200_000;
pub const MIN_MAX_OUTPUT_TOKENS: u32 = 1;
pub const MAX_MAX_OUTPUT_TOKENS: u32 = 32_768;
pub const MIN_TEMPERATURE: f64 = 0.0;
pub const MAX_TEMPERATURE: f64 = 2.0;
pub const DEFAULT_TEMPERATURE: f64 = 0.0;

/// Raw overrides as stored in `ai_providers.options_json` / accepted by the API.
/// Every field is optional: `None` means "use the default".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RawOptions {
    // Embedding provider options
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passage_prefix: Option<String>,
    // LLM provider options
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_top_k: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_token_budget: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_temperature: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingOptions {
    pub batch_size: usize,
    pub concurrency: usize,
    pub timeout_secs: u64,
    pub query_prefix: String,
    pub passage_prefix: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmOptions {
    pub chat_top_k: usize,
    pub context_token_budget: usize,
    /// `None` = not set by the user; the request field is omitted.
    pub max_output_tokens: Option<u32>,
    /// `None` = not set by the user; `DEFAULT_TEMPERATURE` (0) is sent.
    pub temperature: Option<f64>,
    /// When false, the `temperature` request field is omitted entirely.
    pub send_temperature: bool,
    pub timeout_secs: u64,
}

/// Anything that is not valid UTF-8 JSON, has unknown fields, or out-of-range
/// values is rejected for API input. Stored values additionally clamp, so a
/// hand-edited database can never produce zero/absurd settings.
pub fn validate(role: &str, raw: &RawOptions) -> Result<(), AppError> {
    match role {
        "embedding" => {
            if raw.chat_top_k.is_some()
                || raw.context_token_budget.is_some()
                || raw.max_output_tokens.is_some()
                || raw.temperature.is_some()
                || raw.send_temperature.is_some()
            {
                return Err(AppError::BadRequest(
                    "opsi LLM tidak berlaku untuk provider embedding".to_string(),
                ));
            }
            if let Some(value) = raw.batch_size
                && !(MIN_BATCH_SIZE..=MAX_BATCH_SIZE).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "batch_size harus antara {MIN_BATCH_SIZE} dan {MAX_BATCH_SIZE}"
                )));
            }
            if let Some(value) = raw.concurrency
                && !(MIN_CONCURRENCY..=MAX_CONCURRENCY).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "concurrency harus antara {MIN_CONCURRENCY} dan {MAX_CONCURRENCY}"
                )));
            }
            if let Some(value) = raw.timeout_secs
                && !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "timeout_secs harus antara {MIN_TIMEOUT_SECS} dan {MAX_TIMEOUT_SECS}"
                )));
            }
            for (name, prefix) in [
                ("query_prefix", raw.query_prefix.as_deref()),
                ("passage_prefix", raw.passage_prefix.as_deref()),
            ] {
                if let Some(prefix) = prefix
                    && prefix.chars().count() > MAX_PREFIX_CHARS
                {
                    return Err(AppError::BadRequest(format!(
                        "{name} maksimal {MAX_PREFIX_CHARS} karakter"
                    )));
                }
            }
        }
        "llm" => {
            if raw.batch_size.is_some()
                || raw.concurrency.is_some()
                || raw.query_prefix.is_some()
                || raw.passage_prefix.is_some()
            {
                return Err(AppError::BadRequest(
                    "opsi embedding tidak berlaku untuk provider LLM".to_string(),
                ));
            }
            if let Some(value) = raw.chat_top_k
                && !(MIN_CHAT_TOP_K..=MAX_CHAT_TOP_K).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "chat_top_k harus antara {MIN_CHAT_TOP_K} dan {MAX_CHAT_TOP_K}"
                )));
            }
            if let Some(value) = raw.context_token_budget
                && !(MIN_CONTEXT_TOKEN_BUDGET..=MAX_CONTEXT_TOKEN_BUDGET).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "context_token_budget harus antara {MIN_CONTEXT_TOKEN_BUDGET} dan \
                     {MAX_CONTEXT_TOKEN_BUDGET}"
                )));
            }
            if let Some(value) = raw.max_output_tokens
                && !(MIN_MAX_OUTPUT_TOKENS..=MAX_MAX_OUTPUT_TOKENS).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "max_output_tokens harus antara {MIN_MAX_OUTPUT_TOKENS} dan \
                     {MAX_MAX_OUTPUT_TOKENS}"
                )));
            }
            if let Some(value) = raw.temperature
                && (!value.is_finite() || !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&value))
            {
                return Err(AppError::BadRequest(format!(
                    "temperature harus antara {MIN_TEMPERATURE} dan {MAX_TEMPERATURE}"
                )));
            }
            if let Some(value) = raw.timeout_secs
                && !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&value)
            {
                return Err(AppError::BadRequest(format!(
                    "timeout_secs harus antara {MIN_TIMEOUT_SECS} dan {MAX_TIMEOUT_SECS}"
                )));
            }
        }
        other => return Err(AppError::BadRequest(format!("role tidak dikenal: {other}"))),
    }
    Ok(())
}

/// Normalize user input: an empty prefix string is the same as "not set".
pub fn normalized(mut raw: RawOptions) -> RawOptions {
    if raw.query_prefix.as_deref().is_some_and(|value| value.is_empty()) {
        raw.query_prefix = None;
    }
    if raw.passage_prefix.as_deref().is_some_and(|value| value.is_empty()) {
        raw.passage_prefix = None;
    }
    raw
}

pub fn is_empty(raw: &RawOptions) -> bool {
    raw == &RawOptions::default()
}

pub fn embedding_defaults() -> EmbeddingOptions {
    EmbeddingOptions {
        batch_size: DEFAULT_BATCH_SIZE,
        concurrency: DEFAULT_EMBEDDING_CONCURRENCY,
        timeout_secs: DEFAULT_EMBEDDING_TIMEOUT_SECS,
        query_prefix: String::new(),
        passage_prefix: String::new(),
    }
}

pub fn llm_defaults() -> LlmOptions {
    LlmOptions {
        chat_top_k: DEFAULT_CHAT_TOP_K,
        context_token_budget: DEFAULT_CONTEXT_TOKEN_BUDGET,
        max_output_tokens: None,
        temperature: None,
        send_temperature: true,
        timeout_secs: DEFAULT_LLM_TIMEOUT_SECS,
    }
}

fn clamp_prefix(raw: &Option<String>) -> String {
    raw.as_deref()
        .map(|value| value.chars().take(MAX_PREFIX_CHARS).collect())
        .unwrap_or_default()
}

/// Single merge point for embedding options: overrides over defaults, clamped.
pub fn merge_embedding(raw: &RawOptions) -> EmbeddingOptions {
    EmbeddingOptions {
        batch_size: raw
            .batch_size
            .unwrap_or(DEFAULT_BATCH_SIZE)
            .clamp(MIN_BATCH_SIZE, MAX_BATCH_SIZE),
        concurrency: raw
            .concurrency
            .unwrap_or(DEFAULT_EMBEDDING_CONCURRENCY)
            .clamp(MIN_CONCURRENCY, MAX_CONCURRENCY),
        timeout_secs: raw
            .timeout_secs
            .unwrap_or(DEFAULT_EMBEDDING_TIMEOUT_SECS)
            .clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS),
        query_prefix: clamp_prefix(&raw.query_prefix),
        passage_prefix: clamp_prefix(&raw.passage_prefix),
    }
}

/// Single merge point for LLM options: overrides over defaults, clamped.
pub fn merge_llm(raw: &RawOptions) -> LlmOptions {
    LlmOptions {
        chat_top_k: raw
            .chat_top_k
            .unwrap_or(DEFAULT_CHAT_TOP_K)
            .clamp(MIN_CHAT_TOP_K, MAX_CHAT_TOP_K),
        context_token_budget: raw
            .context_token_budget
            .unwrap_or(DEFAULT_CONTEXT_TOKEN_BUDGET)
            .clamp(MIN_CONTEXT_TOKEN_BUDGET, MAX_CONTEXT_TOKEN_BUDGET),
        max_output_tokens: raw
            .max_output_tokens
            .map(|value| value.clamp(MIN_MAX_OUTPUT_TOKENS, MAX_MAX_OUTPUT_TOKENS)),
        temperature: raw
            .temperature
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(MIN_TEMPERATURE, MAX_TEMPERATURE)),
        send_temperature: raw.send_temperature.unwrap_or(true),
        timeout_secs: raw
            .timeout_secs
            .unwrap_or(DEFAULT_LLM_TIMEOUT_SECS)
            .clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS),
    }
}

fn parse_stored(raw: Option<&str>) -> RawOptions {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return RawOptions::default();
    };
    match serde_json::from_str::<RawOptions>(text) {
        Ok(parsed) => normalized(parsed),
        Err(_) => RawOptions::default(),
    }
}

pub fn embedding_options_from_json(raw: Option<&str>) -> EmbeddingOptions {
    merge_embedding(&parse_stored(raw))
}

pub fn llm_options_from_json(raw: Option<&str>) -> LlmOptions {
    merge_llm(&parse_stored(raw))
}

pub fn overridden_embedding(raw: &RawOptions) -> Vec<&'static str> {
    let mut names = Vec::new();
    if raw.batch_size.is_some() {
        names.push("batch_size");
    }
    if raw.concurrency.is_some() {
        names.push("concurrency");
    }
    if raw.timeout_secs.is_some() {
        names.push("timeout_secs");
    }
    if raw.query_prefix.is_some() {
        names.push("query_prefix");
    }
    if raw.passage_prefix.is_some() {
        names.push("passage_prefix");
    }
    names
}

pub fn overridden_llm(raw: &RawOptions) -> Vec<&'static str> {
    let mut names = Vec::new();
    if raw.chat_top_k.is_some() {
        names.push("chat_top_k");
    }
    if raw.context_token_budget.is_some() {
        names.push("context_token_budget");
    }
    if raw.max_output_tokens.is_some() {
        names.push("max_output_tokens");
    }
    if raw.temperature.is_some() {
        names.push("temperature");
    }
    if raw.send_temperature.is_some() {
        names.push("send_temperature");
    }
    if raw.timeout_secs.is_some() {
        names.push("timeout_secs");
    }
    names
}

/// Serialize overrides for storage; empty overrides and parse failures become
/// `None` (NULL in SQLite = all defaults).
pub fn to_stored_json(raw: &RawOptions) -> Option<String> {
    if is_empty(raw) {
        return None;
    }
    serde_json::to_string(raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_equal_legacy_hardcoded_values() {
        let embed = embedding_defaults();
        assert_eq!(embed.batch_size, 32);
        assert_eq!(embed.concurrency, 3);
        assert_eq!(embed.timeout_secs, 120);
        assert_eq!(embed.query_prefix, "");
        assert_eq!(embed.passage_prefix, "");

        let llm = llm_defaults();
        assert_eq!(llm.chat_top_k, 12);
        assert_eq!(llm.timeout_secs, 180);
        assert_eq!(llm.max_output_tokens, None);
        assert_eq!(llm.temperature, None);
        assert!(llm.send_temperature);
        assert_eq!(merge_llm(&RawOptions::default()), llm);
        assert_eq!(merge_embedding(&RawOptions::default()), embed);
    }

    #[test]
    fn null_or_missing_stored_json_means_defaults() {
        assert_eq!(
            embedding_options_from_json(None),
            embedding_defaults()
        );
        assert_eq!(llm_options_from_json(None), llm_defaults());
        assert_eq!(llm_options_from_json(Some("")), llm_defaults());
        assert_eq!(llm_options_from_json(Some("not json")), llm_defaults());
    }

    #[test]
    fn overrides_merge_over_defaults_and_report_overridden_fields() {
        let raw: RawOptions = serde_json::from_str(
            r#"{"batch_size":64,"query_prefix":"query: ","timeout_secs":30}"#,
        )
        .unwrap();
        let embed = merge_embedding(&raw);
        assert_eq!(embed.batch_size, 64);
        assert_eq!(embed.concurrency, 3);
        assert_eq!(embed.timeout_secs, 30);
        assert_eq!(embed.query_prefix, "query: ");
        assert_eq!(
            overridden_embedding(&raw),
            vec!["batch_size", "timeout_secs", "query_prefix"]
        );

        let raw: RawOptions = serde_json::from_str(
            r#"{"chat_top_k":5,"temperature":0.2,"max_output_tokens":512}"#,
        )
        .unwrap();
        let llm = merge_llm(&raw);
        assert_eq!(llm.chat_top_k, 5);
        assert_eq!(llm.context_token_budget, DEFAULT_CONTEXT_TOKEN_BUDGET);
        assert_eq!(llm.temperature, Some(0.2));
        assert!(llm.send_temperature);
        assert_eq!(llm.max_output_tokens, Some(512));
        assert_eq!(llm.timeout_secs, 180);
        assert_eq!(
            overridden_llm(&raw),
            vec!["chat_top_k", "max_output_tokens", "temperature"]
        );
    }

    #[test]
    fn stored_out_of_range_values_are_clamped() {
        let embed = merge_embedding(&RawOptions {
            batch_size: Some(0),
            concurrency: Some(999),
            timeout_secs: Some(0),
            ..RawOptions::default()
        });
        assert_eq!(embed.batch_size, 1);
        assert_eq!(embed.concurrency, MAX_CONCURRENCY);
        assert_eq!(embed.timeout_secs, 1);

        let llm = merge_llm(&RawOptions {
            chat_top_k: Some(0),
            context_token_budget: Some(1),
            max_output_tokens: Some(0),
            temperature: Some(9.0),
            timeout_secs: Some(9999),
            ..RawOptions::default()
        });
        assert_eq!(llm.chat_top_k, 1);
        assert_eq!(llm.context_token_budget, MIN_CONTEXT_TOKEN_BUDGET);
        assert_eq!(llm.max_output_tokens, Some(1));
        assert_eq!(llm.temperature, Some(MAX_TEMPERATURE));
        assert_eq!(llm.timeout_secs, MAX_TIMEOUT_SECS);
    }

    #[test]
    fn invalid_api_values_are_rejected() {
        assert!(validate("embedding", &RawOptions { batch_size: Some(0), ..Default::default() }).is_err());
        assert!(validate("embedding", &RawOptions { concurrency: Some(0), ..Default::default() }).is_err());
        assert!(validate("embedding", &RawOptions { timeout_secs: Some(0), ..Default::default() }).is_err());
        assert!(validate("llm", &RawOptions { chat_top_k: Some(0), ..Default::default() }).is_err());
        assert!(validate("llm", &RawOptions { context_token_budget: Some(0), ..Default::default() }).is_err());
        assert!(validate("llm", &RawOptions { max_output_tokens: Some(0), ..Default::default() }).is_err());
        assert!(validate("llm", &RawOptions { temperature: Some(-1.0), ..Default::default() }).is_err());
        assert!(validate("llm", &RawOptions { temperature: Some(3.0), ..Default::default() }).is_err());
        assert!(validate("llm", &RawOptions { timeout_secs: Some(0), ..Default::default() }).is_err());
        // wrong-role fields are rejected
        assert!(validate("llm", &RawOptions { batch_size: Some(8), ..Default::default() }).is_err());
        assert!(validate("embedding", &RawOptions { chat_top_k: Some(8), ..Default::default() }).is_err());
        // valid values pass
        assert!(validate("embedding", &RawOptions { batch_size: Some(8), timeout_secs: Some(30), ..Default::default() }).is_ok());
        assert!(validate("llm", &RawOptions { chat_top_k: Some(4), temperature: Some(0.0), ..Default::default() }).is_ok());
        assert!(validate("llm", &RawOptions { max_output_tokens: Some(128), ..Default::default() }).is_ok());
        assert!(validate("llm", &RawOptions { send_temperature: Some(false), ..Default::default() }).is_ok());
        assert!(validate("embedding", &RawOptions { send_temperature: Some(false), ..Default::default() }).is_err());
    }

    #[test]
    fn empty_options_serialize_to_null() {
        assert_eq!(to_stored_json(&RawOptions::default()), None);
        let raw = RawOptions { chat_top_k: Some(8), ..Default::default() };
        let stored = to_stored_json(&raw).expect("stored");
        assert_eq!(llm_options_from_json(Some(&stored)).chat_top_k, 8);
    }

    #[test]
    fn send_temperature_false_is_an_override() {
        let raw: RawOptions = serde_json::from_str(r#"{"send_temperature":false}"#).unwrap();
        assert!(!merge_llm(&raw).send_temperature);
        assert_eq!(overridden_llm(&raw), vec!["send_temperature"]);
        let stored = to_stored_json(&raw).expect("stored");
        assert!(!llm_options_from_json(Some(&stored)).send_temperature);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(serde_json::from_str::<RawOptions>(r#"{"nope":1}"#).is_err());
    }
}

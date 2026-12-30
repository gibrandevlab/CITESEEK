// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Wired into search/answer endpoints in later milestones.

use std::cmp::Ordering;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use tokio::sync::Semaphore;

use crate::config::Config;
use crate::errors::AppError;
use crate::models::Paper;
use crate::prompts::{fill_paper_select_prompt, fill_query_expansion_prompt};
use crate::provider_options;

const MAX_LLM_CONCURRENCY: usize = 3;
const MAX_ABSTRACT_CHARS: usize = 1200;

#[derive(Debug, Clone, Serialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryExpansion {
    pub queries: Vec<String>,
    pub english: Vec<String>,
    pub indonesian: Vec<String>,
}

fn clean_query_list(value: Option<&Value>, limit: usize) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        let cleaned = raw.trim();
        if !cleaned.is_empty() && !out.iter().any(|existing| existing == cleaned) {
            out.push(cleaned.to_string());
        }
    };
    match value {
        Value::Array(items) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    push(text);
                }
            }
        }
        Value::String(text) => push(text),
        _ => {}
    }
    out.truncate(limit);
    out
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    /// Sent by default as 0 (or the configured override); omitted when the
    /// provider sets `send_temperature: false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    /// Only sent when the user configured `max_output_tokens` on the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

#[derive(serde::Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<Choice>,
}

#[derive(serde::Deserialize)]
struct Choice {
    message: ChoiceMessage,
}

#[derive(serde::Deserialize)]
struct ChoiceMessage {
    content: Option<String>,
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}

/// Client for an OpenAI-compatible `/chat/completions` endpoint. Calls are
/// capped at three concurrent requests.
#[derive(Clone)]
pub struct LlmClient {
    http: reqwest::Client,
    base_url: String,
    api_keys: Arc<Vec<String>>,
    next_key: Arc<AtomicUsize>,
    model: String,
    semaphore: Arc<Semaphore>,
    db: Option<SqlitePool>,
}

impl LlmClient {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, AppError> {
        Self::with_api_keys(base_url, vec![api_key.into()], model)
    }

    /// Build a client that rotates through a pool of API keys per request.
    pub fn with_api_keys(
        base_url: impl Into<String>,
        api_keys: Vec<String>,
        model: impl Into<String>,
    ) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(provider_options::DEFAULT_LLM_TIMEOUT_SECS))
            .user_agent(crate::source_http::USER_AGENT)
            .build()
            .map_err(|err| AppError::Internal(format!("gagal membuat HTTP client: {err}")))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_keys: Arc::new(
                api_keys
                    .into_iter()
                    .map(|key| key.trim().to_string())
                    .filter(|key| !key.is_empty())
                    .collect(),
            ),
            next_key: Arc::new(AtomicUsize::new(0)),
            model: model.into(),
            semaphore: Arc::new(Semaphore::new(MAX_LLM_CONCURRENCY)),
            db: None,
        })
    }

    pub fn with_db_pool(mut self, pool: SqlitePool) -> Self {
        self.db = Some(pool);
        self
    }

    pub fn from_config(config: &Config) -> Result<Self, AppError> {
        Self::with_api_keys(
            config.llm_base_url.clone(),
            config.llm_api_keys(),
            config.llm_model.clone(),
        )
    }

    pub async fn chat(&self, messages: &[ChatMessage]) -> Result<String, AppError> {
        let permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|err| AppError::Internal(format!("semaphore LLM tertutup: {err}")))?;
        let candidates = self.request_candidates().await?;
        let mut last_error = "tidak ada provider LLM yang aktif".to_string();
        for candidate in candidates {
            let options =
                provider_options::llm_options_from_json(candidate.options_json.as_deref());
            let request = ChatRequest {
                model: &candidate.model_name,
                messages,
                temperature: options.send_temperature.then(|| {
                    options
                        .temperature
                        .unwrap_or(provider_options::DEFAULT_TEMPERATURE)
                }),
                max_tokens: options.max_output_tokens,
            };
            let url = format!(
                "{}/chat/completions",
                candidate.base_url.trim_end_matches('/')
            );
            let mut builder = self
                .http
                .post(&url)
                .timeout(Duration::from_secs(options.timeout_secs))
                .json(&request);
            if !candidate.api_key.is_empty() {
                builder = builder.bearer_auth(&candidate.api_key);
            }
            let response = builder.send().await;
            if let Some(pool) = &self.db {
                crate::ai::mark_key_used(pool, &candidate).await?;
            }
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    last_error = format!(
                        "provider {} gagal dihubungi: {error}",
                        candidate.provider_name
                    );
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                last_error = format!(
                    "provider {} HTTP {status}: {}",
                    candidate.provider_name,
                    truncate_chars(&body, 300)
                );
                continue;
            }
            let parsed = match response.json::<ChatResponse>().await {
                Ok(parsed) => parsed,
                Err(error) => {
                    last_error = format!("respons provider LLM bukan JSON valid: {error}");
                    continue;
                }
            };
            let content = parsed
                .choices
                .into_iter()
                .next()
                .and_then(|choice| choice.message.content)
                .unwrap_or_default();
            let content = content.trim().to_string();
            if !content.is_empty() {
                drop(permit);
                return Ok(content);
            }
            last_error = "LLM mengembalikan konten kosong".to_string();
        }
        Err(AppError::External(last_error))
    }

    async fn request_candidates(&self) -> Result<Vec<crate::ai::ProviderCredential>, AppError> {
        if let Some(pool) = &self.db {
            let candidates = crate::ai::claim_credentials(pool, "llm").await?;
            if !candidates.is_empty() {
                return Ok(candidates);
            }
        }
        let mut keys = Vec::new();
        if self.api_keys.is_empty() {
            keys.push(String::new());
        } else {
            let first = self.next_key.fetch_add(1, AtomicOrdering::Relaxed) % self.api_keys.len();
            keys.extend((0..self.api_keys.len()).map(|offset| {
                self.api_keys[(first + offset) % self.api_keys.len()].clone()
            }));
        }
        Ok(keys
            .into_iter()
            .map(|api_key| crate::ai::ProviderCredential {
                key_id: None,
                provider_id: 0,
                provider_name: "fallback .env".to_string(),
                base_url: self.base_url.clone(),
                model_name: self.model.clone(),
                api_key,
                options_json: None,
            })
            .collect())
    }

    /// Cheap synchronous check whether an LLM API key or custom local endpoint
    /// is configured in `.env`. Callers that also want to check database
    /// providers should call `is_likely_configured_async` or inspect DB state.
    pub fn is_likely_configured(&self) -> bool {
        if !self.api_keys.is_empty() {
            return true;
        }
        let lower = self.base_url.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return false;
        }
        // Local loopback servers (e.g. Ollama/LM Studio) don't require an API key.
        lower.contains("localhost") || lower.contains("127.0.0.1") || lower.contains("[::1]")
    }

    pub(crate) async fn chat_json_with_repair(&self, messages: &[ChatMessage]) -> Result<Value, AppError> {
        let raw = self.chat(messages).await?;
        if let Ok(value) = parse_json_value(&raw) {
            return Ok(value);
        }
        let mut repair_messages = messages.to_vec();
        repair_messages.push(ChatMessage::assistant(raw));
        repair_messages.push(ChatMessage::user(
            "Your previous response was not valid JSON. Reply with ONLY the corrected JSON, with \
             no markdown fences or extra text.",
        ));
        let repaired = self.chat(&repair_messages).await?;
        parse_json_value(&repaired)
    }

    /// Expand a question into 3-5 search queries plus English/Indonesian
    /// variants, all in one LLM call.
    pub async fn expand_queries(
        &self,
        question: &str,
        n_queries: usize,
    ) -> Result<QueryExpansion, AppError> {
        let n_queries = n_queries.clamp(3, 5);
        let messages = vec![ChatMessage::user(fill_query_expansion_prompt(
            n_queries, question,
        ))];
        let value = self.chat_json_with_repair(&messages).await?;
        let expansion = if value.is_array() {
            QueryExpansion {
                queries: clean_query_list(Some(&value), n_queries),
                english: Vec::new(),
                indonesian: Vec::new(),
            }
        } else if value.is_object() {
            QueryExpansion {
                queries: clean_query_list(value.get("queries"), n_queries),
                english: clean_query_list(
                    value.get("en").or_else(|| value.get("english")),
                    n_queries,
                ),
                indonesian: clean_query_list(
                    value.get("id").or_else(|| value.get("indonesian")),
                    n_queries,
                ),
            }
        } else {
            return Err(AppError::InvalidResponse(
                "query expansion bukan array atau objek JSON".to_string(),
            ));
        };
        if expansion.queries.is_empty()
            && expansion.english.is_empty()
            && expansion.indonesian.is_empty()
        {
            return Err(AppError::InvalidResponse(
                "query expansion tidak berisi query".to_string(),
            ));
        }
        Ok(expansion)
    }

    /// Rerank candidate papers with PAPER_SELECT_PROMPT, keeping at most
    /// `max_select` valid candidates ordered by relevance.
    pub async fn rerank_papers(
        &self,
        question: &str,
        candidates: &[Paper],
        max_select: usize,
    ) -> Result<Vec<Paper>, AppError> {
        if candidates.is_empty() || max_select == 0 {
            return Ok(Vec::new());
        }
        let formatted = format_candidates(candidates);
        let messages = vec![ChatMessage::user(fill_paper_select_prompt(
            max_select,
            question,
            &formatted,
        ))];
        let value = self.chat_json_with_repair(&messages).await?;
        let selected = value
            .get("selected")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AppError::InvalidResponse("rerank tidak memiliki array selected".to_string())
            })?;

        let mut picks: Vec<(f64, usize, usize)> = Vec::new();
        let mut seen: Vec<usize> = Vec::new();
        for (order, item) in selected.iter().enumerate() {
            let key = item.get("key").and_then(Value::as_str).unwrap_or_default();
            let Some(index) = parse_candidate_key(key) else {
                continue;
            };
            if index >= candidates.len() || seen.contains(&index) {
                continue;
            }
            seen.push(index);
            let relevance = item
                .get("relevance")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .clamp(0.0, 10.0);
            picks.push((relevance, order, index));
        }
        picks.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(Ordering::Equal)
                .then_with(|| left.1.cmp(&right.1))
        });
        picks.truncate(max_select);
        Ok(picks
            .into_iter()
            .map(|(_, _, index)| candidates[index].clone())
            .collect())
    }
}

fn parse_candidate_key(key: &str) -> Option<usize> {
    let trimmed = key.trim();
    let digits = trimmed
        .strip_prefix('P')
        .or_else(|| trimmed.strip_prefix('p'))?;
    let number: usize = digits.parse().ok()?;
    number.checked_sub(1)
}

fn format_candidates(candidates: &[Paper]) -> String {
    let mut out = String::new();
    for (index, paper) in candidates.iter().enumerate() {
        let abstract_text = paper
            .abstract_text
            .as_deref()
            .map(|text| truncate_chars(text, MAX_ABSTRACT_CHARS))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "(tidak ada abstrak)".to_string());
        let authors = if paper.authors.is_empty() {
            "-".to_string()
        } else {
            paper.authors.join(", ")
        };
        let journal = paper.journal.as_deref().unwrap_or("-");
        let year = paper
            .year
            .map(|year| year.to_string())
            .unwrap_or_else(|| "-".to_string());
        let citations = paper
            .cited_by_count
            .map(|count| count.to_string())
            .unwrap_or_else(|| "-".to_string());
        out.push_str(&format!(
            "P{} | Title: {}\nAuthors: {}\nJournal: {}\nYear: {}\nCitations: {}\nAbstract: {}\n\n",
            index + 1,
            paper.title,
            authors,
            journal,
            year,
            citations,
            abstract_text
        ));
    }
    out
}

fn strip_code_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed.to_string();
    };
    let body = rest
        .find('\n')
        .map(|index| &rest[index + 1..])
        .unwrap_or_default();
    let body = body.trim_end();
    body.strip_suffix("```").unwrap_or(body).trim().to_string()
}

/// Parse model JSON defensively: strip markdown fences first, then fall back to
/// the outermost JSON object/array embedded in surrounding text.
pub fn parse_json_value(raw: &str) -> Result<Value, AppError> {
    let cleaned = strip_code_fences(raw);
    if let Ok(value) = serde_json::from_str::<Value>(&cleaned) {
        return Ok(value);
    }
    let start = [cleaned.find('{'), cleaned.find('[')]
        .into_iter()
        .flatten()
        .min();
    let end = [cleaned.rfind('}'), cleaned.rfind(']')]
        .into_iter()
        .flatten()
        .max();
    if let (Some(start), Some(end)) = (start, end)
        && end > start
        && let Ok(value) = serde_json::from_str::<Value>(&cleaned[start..=end])
    {
        return Ok(value);
    }
    Err(AppError::InvalidResponse(format!(
        "JSON dari LLM tidak valid: {}",
        truncate_chars(&cleaned, 120)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Source;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn completion(content: &str) -> serde_json::Value {
        json!({
            "choices": [{
                "message": {"role": "assistant", "content": content}
            }]
        })
    }

    fn paper(title: &str) -> Paper {
        Paper {
            title: title.to_string(),
            source: Source::OpenAlex,
            ..Paper::default()
        }
    }

    #[test]
    fn parse_json_strips_fences_and_surrounding_text() {
        assert_eq!(
            parse_json_value("```json\n{\"a\": 1}\n```").expect("parses"),
            json!({"a": 1})
        );
        assert_eq!(
            parse_json_value("Here: {\"a\": 2} done").expect("parses"),
            json!({"a": 2})
        );
        assert!(parse_json_value("not json at all").is_err());
    }

    #[tokio::test]
    async fn expand_queries_sends_prompt_and_parses_fenced_json() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(completion("```json\n[\"q1\", \"q2\", \"q3\", \"q4\"]\n```")),
            )
            .mount(&server)
            .await;

        let client = LlmClient::new(server.uri(), "test-key", "test-model").expect("client");
        let expansion = client
            .expand_queries("Does caffeine help?", 4)
            .await
            .expect("expands");
        assert_eq!(
            expansion.queries,
            vec!["q1", "q2", "q3", "q4"]
        );
        assert!(expansion.english.is_empty());
        assert!(expansion.indonesian.is_empty());

        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 1);
        let body: Value = serde_json::from_slice(&requests[0].body).expect("request JSON");
        assert_eq!(body["model"], "test-model");
        // temperature default 0 is sent; max_tokens stays omitted unless overridden
        assert_eq!(body["temperature"], 0.0);
        assert!(body.get("max_tokens").is_none());
        let prompt = body["messages"][0]["content"].as_str().expect("prompt");
        assert!(prompt.contains("Question: Does caffeine help?"));
        assert!(prompt.contains("4 diverse search queries"));
    }

    #[tokio::test]
    async fn expand_queries_repairs_invalid_json_once() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion("not json")))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(completion("[\"alpha\", \"beta\", \"gamma\"]")),
            )
            .mount(&server)
            .await;

        let client = LlmClient::new(server.uri(), "", "test-model").expect("client");
        let expansion = client
            .expand_queries("question", 3)
            .await
            .expect("repair succeeds");
        assert_eq!(expansion.queries, vec!["alpha", "beta", "gamma"]);

        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 2);
        let second: Value = serde_json::from_slice(&requests[1].body).expect("request JSON");
        let messages = second["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2]["role"], "user");
    }

    #[tokio::test]
    async fn expand_queries_parses_bilingual_variants_in_one_call() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion(
                r#"{"queries":["kafein memori"],"en":["caffeine memory"],"id":["kafein memori"]}"#,
            )))
            .mount(&server)
            .await;
        let client = LlmClient::new(server.uri(), "", "test-model").expect("client");
        let expansion = client
            .expand_queries("Apakah kafein meningkatkan memori?", 4)
            .await
            .expect("expands");
        assert_eq!(expansion.queries, vec!["kafein memori"]);
        assert_eq!(expansion.english, vec!["caffeine memory"]);
        assert_eq!(expansion.indonesian, vec!["kafein memori"]);
        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 1);
    }

    #[tokio::test]
    async fn expand_queries_fails_after_failed_repair() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion("still not json")))
            .mount(&server)
            .await;

        let client = LlmClient::new(server.uri(), "", "test-model").expect("client");
        let error = client
            .expand_queries("question", 3)
            .await
            .expect_err("invalid after repair");
        assert!(matches!(error, AppError::InvalidResponse(_)));
        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 2);
    }

    #[tokio::test]
    async fn rerank_orders_by_relevance_and_limits_selection() {
        let server = MockServer::start().await;
        let response = json!({
            "selected": [
                {"key": "P2", "relevance": 9, "reason": "best"},
                {"key": "P9", "relevance": 10, "reason": "unknown"},
                {"key": "P1", "relevance": 7, "reason": "ok"},
                {"key": "P2", "relevance": 10, "reason": "duplicate"},
                {"key": "P3", "relevance": 8, "reason": "good"}
            ]
        });
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion(&response.to_string())))
            .mount(&server)
            .await;

        let client = LlmClient::new(server.uri(), "", "test-model").expect("client");
        let candidates = vec![paper("One"), paper("Two"), paper("Three")];
        let selected = client
            .rerank_papers("question", &candidates, 2)
            .await
            .expect("reranks");
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].title, "Two");
        assert_eq!(selected[1].title, "Three");

        let requests = server.received_requests().await.expect("requests");
        let body: Value = serde_json::from_slice(&requests[0].body).expect("request JSON");
        let prompt = body["messages"][0]["content"].as_str().expect("prompt");
        assert!(prompt.contains("Select at most 2 papers"));
        assert!(prompt.contains("P1 | Title: One"));
        assert!(prompt.contains("P3 | Title: Three"));
    }

    #[tokio::test]
    async fn rerank_empty_input_skips_llm_call() {
        let server = MockServer::start().await;
        let client = LlmClient::new(server.uri(), "", "test-model").expect("client");
        let selected = client
            .rerank_papers("question", &[], 5)
            .await
            .expect("no candidates");
        assert!(selected.is_empty());
        assert!(server.received_requests().await.expect("requests").is_empty());
    }

    #[tokio::test]
    async fn chat_reports_upstream_error_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("server exploded"))
            .mount(&server)
            .await;
        let client = LlmClient::new(server.uri(), "", "test-model").expect("client");
        let error = client
            .chat(&[ChatMessage::user("hi")])
            .await
            .expect_err("fails");
        assert!(matches!(error, AppError::External(_)));
        assert!(error.to_string().contains("500"));
    }

    #[tokio::test]
    async fn chat_rotates_api_keys_from_pool() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion("ok")))
            .mount(&server)
            .await;
        let client = LlmClient::with_api_keys(
            server.uri(),
            vec!["key-one".to_string(), "key-two".to_string()],
            "test-model",
        )
        .expect("client");
        for _ in 0..3 {
            client
                .chat(&[ChatMessage::user("hi")])
                .await
                .expect("call succeeds");
        }
        let requests = server.received_requests().await.expect("requests");
        let auth: Vec<Option<&str>> = requests
            .iter()
            .map(|request| {
                request
                    .headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
            })
            .collect();
        assert_eq!(
            auth,
            vec![
                Some("Bearer key-one"),
                Some("Bearer key-two"),
                Some("Bearer key-one")
            ]
        );
    }

    #[tokio::test]
    async fn chat_sends_provider_temperature_and_max_tokens_only_when_set() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion("ok")))
            .mount(&server)
            .await;
        let pool = crate::db::test_pool().await.unwrap();
        sqlx::query(
            "INSERT INTO ai_providers \
             (role, provider_name, base_url, model_name, is_enabled, options_json) \
             VALUES ('llm', 'L', ?, 'm', 1, ?)",
        )
        .bind(server.uri())
        .bind(r#"{"temperature":0.3,"max_output_tokens":64}"#)
        .execute(&pool)
        .await
        .unwrap();
        let client = LlmClient::with_api_keys(server.uri(), vec![], "fallback")
            .unwrap()
            .with_db_pool(pool.clone());
        client
            .chat(&[ChatMessage::user("hi")])
            .await
            .expect("call succeeds");
        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["temperature"], 0.3);
        assert_eq!(body["max_tokens"], 64);
        pool.close().await;
    }

    #[tokio::test]
    async fn chat_omits_temperature_when_send_temperature_is_false() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(completion("ok")))
            .mount(&server)
            .await;
        let pool = crate::db::test_pool().await.unwrap();
        sqlx::query(
            "INSERT INTO ai_providers \
             (role, provider_name, base_url, model_name, is_enabled, options_json) \
             VALUES ('llm', 'L', ?, 'm', 1, ?)",
        )
        .bind(server.uri())
        .bind(r#"{"send_temperature":false}"#)
        .execute(&pool)
        .await
        .unwrap();
        let client = LlmClient::with_api_keys(server.uri(), vec![], "fallback")
            .unwrap()
            .with_db_pool(pool.clone());
        client
            .chat(&[ChatMessage::user("hi")])
            .await
            .expect("call succeeds");
        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert!(body.get("temperature").is_none());
        pool.close().await;
    }
}

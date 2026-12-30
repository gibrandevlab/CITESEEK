// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Optional LLM relation classification with strict anti-hallucination guards.
//!
//! - Short-circuits immediately via [`LlmClient::is_likely_configured`] when
//!   offline or no API key/local endpoint is configured.
//! - Passes numbered sentences (`[1] ...`, `[2] ...`) so the LLM may only cite
//!   existing sentence IDs.
//! - Validates `sentence_ids` strictly against the input list and downgrades
//!   unsupported `LANGSUNG`/`ANALOGI` claims to `TIDAK_ADA`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::AppError;
use crate::llm::{ChatMessage, LlmClient};

const MAX_EXPLANATION_CHARS: usize = 320;
const MAX_PREDICATE_CHARS: usize = 120;

const CLASSIFY_SYSTEM: &str = r#"You classify the relationship between two scientific concepts X and Y using ONLY the numbered sentences provided.
Respond ONLY with valid JSON in this exact shape:
{"label": "LANGSUNG | ANALOGI | KEBETULAN | TIDAK_ADA | LAINNYA", "predicate": "short phrase", "sentence_ids": [1, 2], "negated": false, "explanation": "brief explanation from the cited sentences only"}

Rules:
- label must be exactly one of: LANGSUNG, ANALOGI, KEBETULAN, TIDAK_ADA, LAINNYA.
- sentence_ids may ONLY contain integer IDs that appear in the input list.
- Set negated to true if the cited sentences deny, refute, or find no effect between X and Y.
- Never invent facts or quote outside the numbered sentences.
- Do not output markdown fences or any text outside the JSON object."#;

/// Strict relation label emitted by LLM classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RelationLabel {
    Langsung,
    Analogi,
    Kebetulan,
    TidakAda,
    Lainnya,
}

impl RelationLabel {
    pub fn from_raw(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "LANGSUNG" => RelationLabel::Langsung,
            "ANALOGI" => RelationLabel::Analogi,
            "KEBETULAN" => RelationLabel::Kebetulan,
            "TIDAK_ADA" | "TIDAK ADA" => RelationLabel::TidakAda,
            _ => RelationLabel::Lainnya,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RelationLabel::Langsung => "LANGSUNG",
            RelationLabel::Analogi => "ANALOGI",
            RelationLabel::Kebetulan => "KEBETULAN",
            RelationLabel::TidakAda => "TIDAK_ADA",
            RelationLabel::Lainnya => "LAINNYA",
        }
    }
}

/// Validated LLM classification grounded in verbatim input sentences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RelationClassification {
    pub label: RelationLabel,
    pub predicate: String,
    pub sentence_ids: Vec<usize>,
    /// Verbatim sentences copied from the input for every valid `sentence_id`.
    #[serde(default)]
    pub cited_sentences: Vec<String>,
    pub negated: bool,
    pub explanation: String,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Split text into 1-indexed numbered sentences for grounded citation.
pub fn split_numbered_sentences(text: &str) -> Vec<(usize, String)> {
    let mut sentences = Vec::new();
    let mut buf = String::new();
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        buf.push(ch);
        let is_end = matches!(ch, '.' | '!' | '?' | '\n')
            && (ch == '\n' || chars.peek().is_none_or(|next| next.is_whitespace()));
        if is_end {
            let trimmed = buf.split_whitespace().collect::<Vec<_>>().join(" ");
            if !trimmed.is_empty() {
                sentences.push((sentences.len() + 1, trimmed));
            }
            buf.clear();
        }
    }
    let tail = buf.split_whitespace().collect::<Vec<_>>().join(" ");
    if !tail.is_empty() {
        sentences.push((sentences.len() + 1, tail));
    }
    sentences
}

/// Validate LLM JSON against the numbered sentences. Drops out-of-range IDs
/// and downgrades unsupported `LANGSUNG`/`ANALOGI` labels to `TIDAK_ADA`.
pub fn validate_classification(
    value: &Value,
    sentences: &[(usize, String)],
) -> Result<RelationClassification, AppError> {
    let obj = value.as_object().ok_or_else(|| {
        AppError::InvalidResponse("output klasifikasi relation bukan objek JSON".to_string())
    })?;
    let raw_label = obj.get("label").and_then(Value::as_str).unwrap_or("LAINNYA");
    let mut label = RelationLabel::from_raw(raw_label);

    let predicate = obj
        .get("predicate")
        .and_then(Value::as_str)
        .map(|s| truncate_chars(s.trim(), MAX_PREDICATE_CHARS))
        .unwrap_or_default();

    let negated = obj.get("negated").and_then(Value::as_bool).unwrap_or(false);

    let mut explanation = obj
        .get("explanation")
        .and_then(Value::as_str)
        .map(|s| truncate_chars(s.trim(), MAX_EXPLANATION_CHARS))
        .unwrap_or_default();

    let mut sentence_ids = Vec::new();
    let mut cited_sentences = Vec::new();
    if let Some(items) = obj.get("sentence_ids").and_then(Value::as_array) {
        for item in items {
            let Some(id) = item
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .or_else(|| item.as_str().and_then(|s| s.trim().parse::<usize>().ok()))
            else {
                continue;
            };
            if sentence_ids.contains(&id) {
                continue;
            }
            if let Some((_, sentence)) = sentences.iter().find(|(sid, _)| *sid == id) {
                sentence_ids.push(id);
                cited_sentences.push(sentence.clone());
            }
        }
    }

    // Anti-hallucination guardrail: substantive claims without any valid
    // cited sentence ID are downgraded to TIDAK_ADA.
    if sentence_ids.is_empty() && matches!(label, RelationLabel::Langsung | RelationLabel::Analogi)
    {
        label = RelationLabel::TidakAda;
        if explanation.is_empty() {
            explanation = "Label diturunkan ke TIDAK_ADA karena tidak ada sentence_ids valid."
                .to_string();
        }
    }

    Ok(RelationClassification {
        label,
        predicate,
        sentence_ids,
        cited_sentences,
        negated,
        explanation,
    })
}

/// Classify the relation between `x` and `y` in `text` using the configured
/// LLM. Returns `None` immediately when offline / no API key is configured,
/// or on any LLM/parse failure (caller falls back to deterministic status).
pub async fn classify_evidence(
    llm: &LlmClient,
    x: &str,
    y: &str,
    text: &str,
) -> Option<RelationClassification> {
    if !llm.is_likely_configured() {
        return None;
    }
    let sentences = split_numbered_sentences(text);
    if sentences.is_empty() {
        return None;
    }
    let numbered = sentences
        .iter()
        .map(|(id, s)| format!("[{id}] {s}"))
        .collect::<Vec<_>>()
        .join("\n");
    let user_prompt = format!(
        "Concept X: {x}\nConcept Y: {y}\n\nNumbered sentences:\n{numbered}"
    );
    let messages = vec![
        ChatMessage::system(CLASSIFY_SYSTEM),
        ChatMessage::user(user_prompt),
    ];
    let value = match llm.chat_json_with_repair(&messages).await {
        Ok(value) => value,
        Err(err) => {
            tracing::warn!(error = %err, "klasifikasi relation LLM gagal; fallback deterministik");
            return None;
        }
    };
    match validate_classification(&value, &sentences) {
        Ok(classification) => Some(classification),
        Err(err) => {
            tracing::warn!(error = %err, "validasi JSON klasifikasi relation gagal; fallback deterministik");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn splits_numbered_sentences_cleanly() {
        let text = "Tempe increases isoflavones. Gut microbiota improves! Does it help?\nYes.";
        let out = split_numbered_sentences(text);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], (1, "Tempe increases isoflavones.".to_string()));
        assert_eq!(out[1], (2, "Gut microbiota improves!".to_string()));
        assert_eq!(out[2], (3, "Does it help?".to_string()));
        assert_eq!(out[3], (4, "Yes.".to_string()));
    }

    #[test]
    fn validates_valid_ids_and_copies_verbatim_sentences() {
        let sentences = split_numbered_sentences(
            "Tempe modulates gut microbiota. Another unrelated sentence.",
        );
        let raw = json!({
            "label": "LANGSUNG",
            "predicate": "modulates",
            "sentence_ids": [1, 1, 99],
            "negated": false,
            "explanation": "Sentence 1 states tempe modulates gut microbiota."
        });
        let cls = validate_classification(&raw, &sentences).unwrap();
        assert_eq!(cls.label, RelationLabel::Langsung);
        assert_eq!(cls.sentence_ids, vec![1]);
        assert_eq!(
            cls.cited_sentences,
            vec!["Tempe modulates gut microbiota.".to_string()]
        );
        assert!(!cls.negated);
    }

    #[test]
    fn downgrades_unsupported_langsung_claim_with_hallucinated_ids() {
        let sentences = split_numbered_sentences("Only one real sentence here.");
        let raw = json!({
            "label": "LANGSUNG",
            "predicate": "cures",
            "sentence_ids": [42],
            "negated": false,
            "explanation": "Hallucinated."
        });
        let cls = validate_classification(&raw, &sentences).unwrap();
        assert_eq!(cls.label, RelationLabel::TidakAda);
        assert!(cls.sentence_ids.is_empty());
        assert!(cls.cited_sentences.is_empty());
    }

    #[tokio::test]
    async fn short_circuits_without_http_call_when_unconfigured() {
        let llm = LlmClient::new("https://api.example.invalid/v1", "", "model").unwrap();
        assert!(!llm.is_likely_configured());
        let res = classify_evidence(&llm, "tempe", "microbiota", "Tempe affects microbiota.").await;
        assert!(res.is_none());
    }
}

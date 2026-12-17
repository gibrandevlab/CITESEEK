// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Prompt helpers are wired in later milestones.

// Prompt templates copied from scaffold/prompts.py (two-stage paper-QA app).
// JSON braces in these strings are literal; do not use format! on them.

pub const QUERY_EXPANSION_PROMPT: &str = r#"You are a scientific literature search assistant.
Convert the user's question into {n_queries} diverse search queries for
OpenAlex/Crossref. Use precise scientific terms and synonyms; include
abbreviations, method names, or dataset names when relevant.
Also provide the same {n_queries} queries written in English and in Indonesian
(keep technical terms natural; do not translate them blindly).
Return ONLY a JSON object with this shape:
{"queries": ["query 1", "query 2"], "en": ["query 1 en"], "id": ["query 1 id"]}
Do not explain, do not add markdown.

Question: {question}
"#;

pub const PAPER_SELECT_PROMPT: &str = r#"You are screening literature search results for a scientific question.
Each candidate has a key, title, abstract, journal, year, and citation count.
Select the papers that can plausibly help answer the question.
Prefer peer-reviewed, reputable sources and recent work when the question
requires timely information. Do not select a paper based only on superficial
keyword overlap; it must contain information relevant to the question.
Return ONLY valid JSON with this shape:
{"selected": [{"key": "P3", "relevance": 8, "reason": "one short sentence"}]}
relevance is an integer 0-10. If no paper applies, return {"selected": []}.
Select at most {max_select} papers, best first.

Question: {question}

Candidates:
{papers}
"#;

pub const CHUNK_SUMMARY_SYSTEM: &str = r#"You extract evidence from scientific text for question answering.
Respond ONLY with valid JSON in this exact shape:
{"summary": "...", "relevance_score": 0-10}

Rules:
- summary: concise but specific evidence from the excerpt. Keep exact numbers,
  equations, gene/drug names, and short direct quotes when useful.
- Do NOT answer the question. Only extract the evidence a reader would need.
- If the excerpt is irrelevant, leave summary as "" and set relevance_score to 0.
- Never invent content that is not in the excerpt.
- Do not output markdown fences or any text outside the JSON object.
"#;

pub const CHUNK_SUMMARY_PROMPT: &str = r#"Question: {question}

Excerpt from {citation}:
---
{text}
---
"#;

pub const ANSWER_PROMPT: &str = r#"Answer the question using ONLY the sources in the context below.

Each source block starts with a citation key like [S1] and includes metadata
(journal, year, DOI). The context may contain excerpts from full text or,
when full text was unavailable, only the abstract; the metadata states which.

Context:
{context}
---

Question: {question}

Rules:
- Use only information present in the context. If the context is insufficient,
  say so explicitly and state what is missing; do not guess.
- Support every claim with citation keys at the end of the sentence, for
  example: "The method reached 92% accuracy [S1]." or "[S1][S3]".
- Only use citation keys that appear in the context. Never invent keys,
  DOIs, authors, journal names, or numbers.
- If a source is abstract-only, do not claim details that abstracts typically
  omit (specific tables, figures, experimental protocols).
- Include specific numbers, units, and equations when they appear in the context.
- Answer in the same language as the question.
- Be concise and scientific: no greetings, no filler, no repetition.
- Do not write a separate reference list; the application renders it from
  metadata using the citation keys.

Answer ({answer_length}):
"#;

pub const NO_EVIDENCE_MESSAGE: &str = "Informasi yang cukup untuk menjawab pertanyaan ini tidak ditemukan di paper yang berhasil diambil.";

pub const METADATA_EXTRACTION_PROMPT: &str = r#"Extract bibliographic metadata from the text below.
Return ONLY valid JSON: {"title": ..., "authors": [...], "journal": ...,
"year": ..., "doi": ...}
Use null for any field not present. Do not guess or fabricate values.

Text:
{text}
"#;

pub const FOLLOWUP_REWRITE_PROMPT: &str = r#"Rewrite the user's follow-up message into a standalone research question.
Use the previous conversation only to resolve pronouns, references, and missing
context. Do not answer the question. Do not add facts that are not in the
conversation. Return only the standalone question, with no quotes or markdown.

Previous conversation:
{history}

Follow-up message: {question}
"#;

pub const COMPARISON_SYSTEM: &str = r#"You extract structured comparison fields from scientific paper excerpts.
Respond ONLY with valid JSON in this exact shape:
{"metode": {"nilai": "...", "halaman": [1]}, "data": {"nilai": "...", "halaman": [1]}, "hasil": {"nilai": "...", "halaman": [1]}, "keterbatasan": {"nilai": "...", "halaman": [1]}}

Rules:
- Use only information present in the excerpts; never invent content.
- Each nilai must be concise and specific; keep exact numbers, units, and dataset names.
- halaman lists only page numbers printed in the excerpt headers; use [] when no page is available (for example, abstract-only entries).
- If the excerpts contain no evidence for a field, set nilai to exactly "tidak disebutkan" and halaman to [].
- Do not output markdown fences or any text outside the JSON object.
"#;

pub const COMPARISON_PROMPT: &str = r#"Paper: {title}

Excerpts:
{chunks}
"#;

pub fn fill_query_expansion_prompt(n_queries: usize, question: &str) -> String {
    QUERY_EXPANSION_PROMPT
        .replace("{n_queries}", &n_queries.to_string())
        .replace("{question}", question)
}

pub fn fill_paper_select_prompt(max_select: usize, question: &str, papers: &str) -> String {
    PAPER_SELECT_PROMPT
        .replace("{max_select}", &max_select.to_string())
        .replace("{question}", question)
        .replace("{papers}", papers)
}

pub fn fill_chunk_summary_prompt(question: &str, citation: &str, text: &str) -> String {
    CHUNK_SUMMARY_PROMPT
        .replace("{question}", question)
        .replace("{citation}", citation)
        .replace("{text}", text)
}

pub fn fill_answer_prompt(question: &str, context: &str, answer_length: &str) -> String {
    ANSWER_PROMPT
        .replace("{answer_length}", answer_length)
        .replace("{question}", question)
        .replace("{context}", context)
}

pub fn fill_metadata_extraction_prompt(text: &str) -> String {
    METADATA_EXTRACTION_PROMPT.replace("{text}", text)
}

pub fn fill_followup_prompt(history: &str, question: &str) -> String {
    FOLLOWUP_REWRITE_PROMPT
        .replace("{history}", history)
        .replace("{question}", question)
}

pub fn fill_comparison_prompt(title: &str, chunks: &str) -> String {
    COMPARISON_PROMPT
        .replace("{title}", title)
        .replace("{chunks}", chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_expansion_prompt_fills_placeholders() {
        let filled = fill_query_expansion_prompt(4, "Does caffeine improve memory?");
        assert!(!filled.contains("{n_queries}"));
        assert!(!filled.contains("{question}"));
        assert!(filled.contains("4 diverse search queries"));
        assert!(filled.contains("Does caffeine improve memory?"));
    }

    #[test]
    fn paper_select_prompt_fills_placeholders() {
        let filled = fill_paper_select_prompt(10, "Q?", "P1: Some paper");
        assert!(!filled.contains("{max_select}"));
        assert!(!filled.contains("{question}"));
        assert!(!filled.contains("{papers}"));
        assert!(filled.contains("Select at most 10 papers"));
        assert!(filled.contains("P1: Some paper"));
    }

    #[test]
    fn chunk_summary_prompt_fills_placeholders() {
        let filled = fill_chunk_summary_prompt("Q?", "Paper (2024)", "excerpt body");
        assert!(!filled.contains("{question}"));
        assert!(!filled.contains("{citation}"));
        assert!(!filled.contains("{text}"));
        assert!(filled.contains("excerpt body"));
    }

    #[test]
    fn answer_prompt_fills_placeholders_and_keeps_json_forms() {
        let filled = fill_answer_prompt("Q?", "[S1] context", "concise");
        assert!(!filled.contains("{answer_length}"));
        assert!(!filled.contains("{question}"));
        assert!(!filled.contains("{context}"));
        assert!(filled.contains("Answer (concise):"));
        assert!(filled.contains("[S1] context"));
    }

    #[test]
    fn metadata_prompt_fills_text() {
        let filled = fill_metadata_extraction_prompt("Title: X");
        assert!(!filled.contains("{text}"));
        assert!(filled.contains("Title: X"));
    }

    #[test]
    fn no_evidence_message_is_indonesian() {
        assert!(NO_EVIDENCE_MESSAGE.contains("tidak ditemukan"));
    }

    #[test]
    fn followup_prompt_fills_history_and_question() {
        let filled = fill_followup_prompt("T: kafein? J: meningkatkan memori.", "Bagaimana dosisnya?");
        assert!(!filled.contains("{history}"));
        assert!(!filled.contains("{question}"));
        assert!(filled.contains("T: kafein?"));
        assert!(filled.contains("Bagaimana dosisnya?"));
    }

    #[test]
    fn comparison_prompt_fills_title_and_chunks() {
        let filled = fill_comparison_prompt("Judul Paper", "Halaman 1: isi");
        assert!(!filled.contains("{title}"));
        assert!(!filled.contains("{chunks}"));
        assert!(filled.contains("Judul Paper"));
        assert!(filled.contains("Halaman 1: isi"));
        assert!(COMPARISON_SYSTEM.contains("tidak disebutkan"));
    }
}

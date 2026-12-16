// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::HashMap;

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::AppError;
use crate::llm::{ChatMessage, LlmClient, parse_json_value};
use crate::models::{Chunk, Paper};
use crate::prompts::{
    CHUNK_SUMMARY_SYSTEM, NO_EVIDENCE_MESSAGE, fill_answer_prompt, fill_chunk_summary_prompt,
};

const SUMMARY_CONCURRENCY: usize = 3;
const MIN_RELEVANCE: f64 = 6.0;

#[derive(Debug, Clone)]
pub struct EvidenceItem {
    pub chunk: Chunk,
    pub paper: Paper,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCitation {
    pub key: String,
    pub page: Option<i32>,
    pub is_abstract: bool,
    pub chunk_index: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceGroup {
    pub paper: Paper,
    pub citations: Vec<SourceCitation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnswerResult {
    pub answer: String,
    pub sources: Vec<SourceGroup>,
    pub warnings: Vec<String>,
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn citation_label(paper: &Paper, chunk: &Chunk) -> String {
    let year = paper
        .year
        .map(|year| year.to_string())
        .unwrap_or_else(|| "tanpa tahun".to_string());
    let page = chunk
        .page
        .map(|page| format!(", hal. {page}"))
        .unwrap_or_default();
    format!(
        "{} ({year}{page})",
        truncate_chars(paper.title.trim(), 240)
    )
}

async fn summarize_chunk(
    llm: &LlmClient,
    question: &str,
    item: &EvidenceItem,
) -> Result<Option<String>, AppError> {
    let citation = citation_label(&item.paper, &item.chunk);
    let messages = vec![
        ChatMessage::system(CHUNK_SUMMARY_SYSTEM),
        ChatMessage::user(fill_chunk_summary_prompt(
            question,
            &citation,
            &item.chunk.text,
        )),
    ];
    let raw = llm.chat(&messages).await?;
    let value = parse_json_value(&raw)?;
    let summary = value
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let relevance = value
        .get("relevance_score")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if summary.is_empty() || relevance < MIN_RELEVANCE {
        return Ok(None);
    }
    Ok(Some(summary))
}

fn format_context(entries: &[(String, EvidenceItem, String)]) -> String {
    let mut context = String::new();
    for (key, item, summary) in entries {
        let paper = &item.paper;
        let journal = paper.journal.as_deref().unwrap_or("-");
        let year = paper
            .year
            .map(|year| year.to_string())
            .unwrap_or_else(|| "-".to_string());
        let doi = paper.doi.as_deref().unwrap_or("-");
        let mut markers = Vec::new();
        if paper.is_preprint {
            markers.push("preprint");
        }
        if item.chunk.is_abstract {
            markers.push("abstract-only");
        } else {
            markers.push("fulltext");
        }
        let page = item
            .chunk
            .page
            .map(|page| page.to_string())
            .unwrap_or_else(|| "-".to_string());
        context.push_str(&format!(
            "[{key}] {}\nJournal: {journal}; Year: {year}; DOI: {doi}; Sumber: {}; Halaman: {page}\nEvidence: {summary}\n\n",
            paper.title,
            markers.join(", ")
        ));
    }
    context
}

fn citation_numbers(inner: &str) -> Option<Vec<usize>> {
    let mut numbers = Vec::new();
    let mut token = String::new();
    let flush = |token: &mut String, numbers: &mut Vec<usize>| {
        let trimmed = token.trim();
        if trimmed.len() >= 2 {
            let mut chars = trimmed.chars();
            let first = chars.next().unwrap_or(' ');
            if (first == 'S' || first == 's')
                && chars.clone().all(|c| c.is_ascii_digit())
                && let Ok(number) = chars.as_str().parse::<usize>()
                && !numbers.contains(&number)
            {
                numbers.push(number);
                token.clear();
                return;
            }
        }
        token.clear();
    };
    for ch in inner.chars() {
        if ch.is_ascii_alphanumeric() {
            token.push(ch);
        } else {
            flush(&mut token, &mut numbers);
        }
    }
    flush(&mut token, &mut numbers);
    if numbers.is_empty() {
        None
    } else {
        Some(numbers)
    }
}

/// Validate `[S#]` citations against keys present in the context, drop invalid
/// keys, and append page numbers from the app's own metadata.
pub fn format_citations(
    answer: &str,
    page_map: &HashMap<String, Option<i32>>,
) -> (String, Vec<String>) {
    let mut output = String::new();
    let mut used: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    while cursor < answer.len() {
        let rest = &answer[cursor..];
        if let Some(open_rel) = rest.find('[') {
            let open = cursor + open_rel;
            output.push_str(&answer[cursor..open]);
            if let Some(close_rel) = answer[open + 1..].find(']') {
                let close = open + 1 + close_rel;
                let inner = &answer[open + 1..close];
                if let Some(numbers) = citation_numbers(inner) {
                    for number in numbers {
                        let key = format!("S{number}");
                        if let Some(page) = page_map.get(&key) {
                            match page {
                                Some(page) => output.push_str(&format!("[{key}, hal. {page}]")),
                                None => output.push_str(&format!("[{key}]")),
                            }
                            if !used.contains(&key) {
                                used.push(key);
                            }
                        }
                    }
                    cursor = close + 1;
                    continue;
                }
                output.push_str(&answer[open..=close]);
                cursor = close + 1;
                continue;
            }
            output.push('[');
            cursor = open + 1;
            continue;
        }
        output.push_str(rest);
        break;
    }
    (output, used)
}

fn build_sources(entries: &[(String, EvidenceItem)], used: &[String]) -> Vec<SourceGroup> {
    let mut groups: Vec<SourceGroup> = Vec::new();
    for key in used {
        let Some((_, item)) = entries.iter().find(|(entry_key, _)| entry_key == key) else {
            continue;
        };
        let citation = SourceCitation {
            key: key.clone(),
            page: item.chunk.page,
            is_abstract: item.chunk.is_abstract,
            chunk_index: item.chunk.chunk_index,
            text: item.chunk.text.clone(),
        };
        let same_paper = |group: &SourceGroup| match (&group.paper.id, &item.paper.id) {
            (Some(left), Some(right)) => left == right,
            _ => group.paper.title == item.paper.title && group.paper.year == item.paper.year,
        };
        if let Some(group) = groups.iter_mut().find(|group| same_paper(group)) {
            group.citations.push(citation);
        } else {
            groups.push(SourceGroup {
                paper: item.paper.clone(),
                citations: vec![citation],
            });
        }
    }
    groups
}

/// Summarize retrieved chunks, drop low relevance, answer with the shared
/// ANSWER_PROMPT, then validate/map citations from the app's metadata.
pub async fn answer_question(
    llm: &LlmClient,
    question: &str,
    answer_length: &str,
    items: Vec<EvidenceItem>,
) -> Result<AnswerResult, AppError> {
    if items.is_empty() {
        return Ok(AnswerResult {
            answer: NO_EVIDENCE_MESSAGE.to_string(),
            sources: Vec::new(),
            warnings: Vec::new(),
        });
    }
    let total = items.len();
    let question_owned = question.to_string();
    let llm_client = llm.clone();
    let results: Vec<(usize, EvidenceItem, Result<Option<String>, AppError>)> = stream::iter(
        items.into_iter().enumerate(),
    )
    .map(|(index, item)| {
        let client = llm_client.clone();
        let question = question_owned.clone();
        async move {
            let result = summarize_chunk(&client, &question, &item).await;
            (index, item, result)
        }
    })
    .buffer_unordered(SUMMARY_CONCURRENCY)
    .collect()
    .await;

    let mut ordered = results;
    ordered.sort_by_key(|(index, _, _)| *index);
    let mut kept: Vec<(String, EvidenceItem, String)> = Vec::new();
    let mut warnings = Vec::new();
    let mut errors: Vec<AppError> = Vec::new();
    let mut key_counter = 0usize;
    for (_, item, result) in ordered {
        match result {
            Ok(Some(summary)) => {
                key_counter += 1;
                kept.push((format!("S{key_counter}"), item, summary));
            }
            Ok(None) => {}
            Err(err) => {
                warnings.push(format!(
                    "ringkasan chunk gagal untuk {}: {err}",
                    truncate_chars(&item.paper.title, 80)
                ));
                errors.push(err);
            }
        }
    }
    if kept.is_empty() {
        if errors.len() == total && !errors.is_empty() {
            return Err(errors.remove(0));
        }
        return Ok(AnswerResult {
            answer: NO_EVIDENCE_MESSAGE.to_string(),
            sources: Vec::new(),
            warnings,
        });
    }

    let context = format_context(&kept);
    let answer_raw = llm
        .chat(&[ChatMessage::user(fill_answer_prompt(
            question,
            &context,
            answer_length,
        ))])
        .await?;
    let page_map: HashMap<String, Option<i32>> = kept
        .iter()
        .map(|(key, item, _)| (key.clone(), item.chunk.page))
        .collect();
    let (answer, used) = format_citations(&answer_raw, &page_map);
    if used.is_empty() {
        return Ok(AnswerResult {
            answer: NO_EVIDENCE_MESSAGE.to_string(),
            sources: Vec::new(),
            warnings,
        });
    }
    let entries: Vec<(String, EvidenceItem)> = kept
        .into_iter()
        .map(|(key, item, _)| (key, item))
        .collect();
    let sources = build_sources(&entries, &used);
    Ok(AnswerResult {
        answer,
        sources,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Source;

    fn page_map(pairs: &[(&str, Option<i32>)]) -> HashMap<String, Option<i32>> {
        pairs
            .iter()
            .map(|(key, page)| ((*key).to_string(), *page))
            .collect()
    }

    #[test]
    fn citations_drop_unknown_keys_and_add_page_numbers() {
        let pages = page_map(&[("S1", Some(5)), ("S2", None), ("S3", Some(7))]);
        let (answer, used) = format_citations(
            "A [S1] B [S9] C [S2][S3] D [S1, S2] E [1].",
            &pages,
        );
        assert_eq!(
            answer,
            "A [S1, hal. 5] B  C [S2][S3, hal. 7] D [S1, hal. 5][S2] E [1]."
        );
        assert_eq!(used, vec!["S1", "S2", "S3"]);
    }

    #[test]
    fn answer_with_only_unknown_citations_has_no_used_keys() {
        let pages = page_map(&[("S1", Some(2))]);
        let (_, used) = format_citations("Tidak ada bukti [S8][S9].", &pages);
        assert!(used.is_empty());
    }

    #[test]
    fn source_groups_are_grouped_by_paper_and_keep_pages() {
        let paper_a = Paper {
            id: Some("paper-a".to_string()),
            title: "Paper A".to_string(),
            year: Some(2024),
            source: Source::OpenAlex,
            ..Paper::default()
        };
        let paper_b = Paper {
            id: Some("paper-b".to_string()),
            title: "Paper B".to_string(),
            year: Some(2023),
            source: Source::OpenAlex,
            ..Paper::default()
        };
        let chunk = |index: i64, page: Option<i32>, paper: &str| Chunk {
            id: index,
            paper_id: paper.to_string(),
            page,
            chunk_index: index,
            text: format!("teks {index}"),
            is_abstract: page.is_none(),
        };
        let entries = vec![
            (
                "S1".to_string(),
                EvidenceItem {
                    chunk: chunk(0, Some(3), "paper-a"),
                    paper: paper_a.clone(),
                },
            ),
            (
                "S2".to_string(),
                EvidenceItem {
                    chunk: chunk(1, None, "paper-b"),
                    paper: paper_b.clone(),
                },
            ),
            (
                "S3".to_string(),
                EvidenceItem {
                    chunk: chunk(2, Some(9), "paper-a"),
                    paper: paper_a,
                },
            ),
        ];
        let used = vec!["S1".to_string(), "S2".to_string(), "S3".to_string()];
        let groups = build_sources(&entries, &used);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].paper.id.as_deref(), Some("paper-a"));
        assert_eq!(groups[0].citations.len(), 2);
        assert_eq!(groups[0].citations[0].page, Some(3));
        assert_eq!(groups[0].citations[1].page, Some(9));
        assert_eq!(groups[1].paper.id.as_deref(), Some("paper-b"));
        assert!(groups[1].citations[0].is_abstract);
        assert_eq!(groups[1].citations[0].page, None);
    }

    #[test]
    fn context_contains_metadata_and_source_markers() {
        let paper = Paper {
            id: Some("p".to_string()),
            title: "Judul".to_string(),
            journal: Some("Jurnal".to_string()),
            year: Some(2025),
            doi: Some("10.1/x".to_string()),
            is_preprint: true,
            source: Source::OpenAlex,
            ..Paper::default()
        };
        let item = EvidenceItem {
            chunk: Chunk {
                id: 1,
                paper_id: "p".to_string(),
                page: None,
                chunk_index: 0,
                text: "abstrak".to_string(),
                is_abstract: true,
            },
            paper,
        };
        let context = format_context(&[("S1".to_string(), item, "bukti".to_string())]);
        assert!(context.contains("[S1] Judul"));
        assert!(context.contains("Journal: Jurnal; Year: 2025; DOI: 10.1/x"));
        assert!(context.contains("preprint, abstract-only"));
        assert!(context.contains("Evidence: bukti"));
    }
}

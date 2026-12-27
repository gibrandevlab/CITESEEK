// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::{HashMap, HashSet};

use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::AppError;
use crate::ingestion::strip_common_page_furniture;
use crate::llm::{ChatMessage, LlmClient, parse_json_value};
use crate::models::{Chunk, Paper};
use crate::prompts::{
    CHUNK_SUMMARY_SYSTEM, NO_EVIDENCE_MESSAGE, fill_answer_prompt, fill_chunk_summary_prompt,
};

const SUMMARY_CONCURRENCY: usize = 3;
const MIN_RELEVANCE: f64 = 6.0;
const STOP_WORDS: &[&str] = &[
    "and", "are", "but", "for", "from", "have", "has", "that", "the", "their", "there",
    "these", "this", "those", "was", "were", "with", "what", "when", "where", "which",
    "who", "why", "how", "into", "about", "than", "then", "they", "them", "also", "such",
    "can", "could", "would", "should", "not", "its", "our", "you", "your", "yang", "dan",
    "dari", "dalam", "dengan", "untuk", "pada", "adalah", "atau", "ini", "itu", "sebagai",
    "oleh", "akan", "tidak", "juga", "dapat", "bisa", "mereka", "kita", "kami", "saya",
    "apa", "apakah", "bagaimana", "mengapa", "kapan", "dimana", "mana", "bahwa", "karena",
    "jika", "maka", "lebih", "serta", "telah", "sudah", "belum", "hanya", "secara",
];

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
    #[serde(default)]
    pub label: String,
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

fn is_abbreviation_before(text: &str, dot_index: usize) -> bool {
    let prefix = &text[..dot_index];
    let token = prefix
        .rsplit(|ch: char| ch.is_whitespace() || matches!(ch, '(' | '[' | '"' | '\''))
        .next()
        .unwrap_or("");
    let normalized = token
        .trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '.')
        .to_lowercase();
    if normalized.len() <= 3 && normalized.contains('.') {
        return true;
    }
    matches!(
        normalized.as_str(),
        "al"
            | "vol"
            | "no"
            | "nos"
            | "pp"
            | "p"
            | "fig"
            | "figs"
            | "eq"
            | "eqs"
            | "etc"
            | "dr"
            | "mr"
            | "mrs"
            | "ms"
            | "prof"
            | "st"
            | "vs"
            | "jr"
            | "sr"
            | "inc"
            | "ltd"
            | "co"
            | "ed"
            | "eds"
            | "approx"
            | "ca"
            | "cf"
            | "ch"
            | "sec"
            | "e.g"
            | "i.e"
    )
}

fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut sentences = Vec::new();
    let mut start = 0usize;
    for (pos, &(index, ch)) in chars.iter().enumerate() {
        if !matches!(ch, '.' | '!' | '?') {
            continue;
        }
        if ch == '.' && is_abbreviation_before(text, index) {
            continue;
        }
        let mut next = pos + 1;
        if next >= chars.len() || !chars[next].1.is_whitespace() {
            continue;
        }
        while next < chars.len() && chars[next].1.is_whitespace() {
            next += 1;
        }
        if next >= chars.len() {
            continue;
        }
        let after = chars[next].1;
        let starts_sentence = after.is_uppercase()
            || matches!(after, '"' | '\'' | '\u{201C}' | '\u{2018}' | '(' | '[' | '\u{00AB}');
        if !starts_sentence {
            continue;
        }
        let end = index + ch.len_utf8();
        let sentence = text[start..end].trim();
        if !sentence.is_empty() {
            sentences.push(sentence.to_string());
        }
        start = chars[next].0;
    }
    let tail = text[start..].trim();
    if !tail.is_empty() {
        sentences.push(tail.to_string());
    }
    sentences
}

fn content_terms(text: &str) -> HashSet<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.chars().count() >= 4)
        .map(|word| word.to_lowercase())
        .filter(|word| !STOP_WORDS.contains(&word.as_str()))
        .collect()
}

/// Pick a contiguous 2-3 sentence window from the chunk. Contiguous text keeps
/// the displayed citation readable and gives the viewer's start/end anchors a
/// reasonable distance to bridge. The window with the most question terms wins;
/// ties prefer the shorter (two-sentence) window.
fn select_citation_text(text: &str, question: &str) -> String {
    let cleaned = strip_common_page_furniture(text);
    let sentences = split_sentences(&cleaned);
    if sentences.is_empty() {
        return cleaned;
    }
    if sentences.len() <= 2 {
        return sentences.join(" ");
    }
    let query_terms = content_terms(question);
    let sentence_scores: Vec<usize> = sentences
        .iter()
        .map(|sentence| {
            let terms = content_terms(sentence);
            terms
                .iter()
                .filter(|term| query_terms.contains(*term))
                .count()
        })
        .collect();
    let mut best_start = 0usize;
    let mut best_len = 2usize;
    let mut best_score = 0usize;
    for len in [2usize, 3usize] {
        if sentences.len() < len {
            continue;
        }
        for start in 0..=sentences.len() - len {
            let score: usize = sentence_scores[start..start + len].iter().sum();
            if score > best_score {
                best_start = start;
                best_len = len;
                best_score = score;
            }
        }
    }
    sentences[best_start..best_start + best_len].join(" ")
}

fn citation_label(paper: &Paper, chunk: &Chunk) -> String {
    paper.citation_label(chunk.page, chunk.is_abstract)
}

#[derive(Debug, Clone)]
pub struct CitationMeta {
    pub label: String,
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
/// keys, and replace each valid key with the app's author-year label
/// (`[Penulis, Tahun, hlm. X]` or `[Penulis, Tahun, Abstrak]`).
pub fn format_citations(
    answer: &str,
    citation_map: &HashMap<String, CitationMeta>,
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
                        if let Some(meta) = citation_map.get(&key) {
                            output.push_str(&meta.label);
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

fn build_sources(
    entries: &[(String, EvidenceItem)],
    used: &[String],
    question: &str,
) -> Vec<SourceGroup> {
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
            text: select_citation_text(&item.chunk.text, question),
            label: item
                .paper
                .citation_label(item.chunk.page, item.chunk.is_abstract),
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
    let citation_map: HashMap<String, CitationMeta> = kept
        .iter()
        .map(|(key, item, _)| {
            (
                key.clone(),
                CitationMeta {
                    label: item
                        .paper
                        .citation_label(item.chunk.page, item.chunk.is_abstract),
                },
            )
        })
        .collect();
    let (answer, used) = format_citations(&answer_raw, &citation_map);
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
    let sources = build_sources(&entries, &used, question);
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

    fn citation_map(pairs: &[(&str, &str)]) -> HashMap<String, CitationMeta> {
        pairs
            .iter()
            .map(|(key, label)| {
                (
                    (*key).to_string(),
                    CitationMeta {
                        label: (*label).to_string(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn citations_drop_unknown_keys_and_use_author_year_labels() {
        let citations = citation_map(&[
            ("S1", "[Penulis A, 2024, hlm. 5]"),
            ("S2", "[Penulis B, 2023, Abstrak]"),
            ("S3", "[Penulis C, 2022, hlm. 7]"),
        ]);
        let (answer, used) = format_citations(
            "A [S1] B [S9] C [S2][S3] D [S1, S2] E [1].",
            &citations,
        );
        assert_eq!(
            answer,
            "A [Penulis A, 2024, hlm. 5] B  C [Penulis B, 2023, Abstrak][Penulis C, 2022, hlm. 7] D [Penulis A, 2024, hlm. 5][Penulis B, 2023, Abstrak] E [1]."
        );
        assert_eq!(used, vec!["S1", "S2", "S3"]);
    }

    #[test]
    fn answer_with_only_unknown_citations_has_no_used_keys() {
        let citations = citation_map(&[("S1", "[Penulis A, 2024, hlm. 2]")]);
        let (_, used) = format_citations("Tidak ada bukti [S8][S9].", &citations);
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
        let groups = build_sources(&entries, &used, "");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].paper.id.as_deref(), Some("paper-a"));
        assert_eq!(groups[0].citations.len(), 2);
        assert_eq!(groups[0].citations[0].page, Some(3));
        assert_eq!(groups[0].citations[1].page, Some(9));
        assert_eq!(
            groups[0].citations[0].label,
            "[Anonim, 2024, hlm. 3]"
        );
        assert_eq!(groups[1].paper.id.as_deref(), Some("paper-b"));
        assert!(groups[1].citations[0].is_abstract);
        assert_eq!(groups[1].citations[0].page, None);
        assert_eq!(groups[1].citations[0].label, "[Anonim, 2023, Abstrak]");
    }

    #[test]
    fn citation_text_keeps_two_or_three_relevant_sentences() {
        let text = "Latar belakang penelitian ini. Pupuk mahal menekan petani. Petani sawit menghadapi biaya produksi tinggi. Kesimpulan umum.";
        let selected = select_citation_text(text, "mengapa petani sawit kesulitan biaya pupuk");
        assert!(selected.contains("Pupuk mahal menekan petani"));
        assert!(selected.contains("Petani sawit menghadapi biaya produksi tinggi"));
        assert!(!selected.contains("Latar belakang"));
        assert!(!selected.contains("Kesimpulan umum"));
        assert!(selected.split(". ").count() <= 3);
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

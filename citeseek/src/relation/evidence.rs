// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Local sentence splitting, alias-aware token window co-occurrence detection,
//! and honest evidence grading for X & Y Relation Finder.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::models::Paper;

/// Default co-occurrence window radius (in tokens) around X and Y matches.
pub const DEFAULT_WINDOW_TOKENS: usize = 50;

/// Honest evidence status for a candidate paper or overall relation card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RelationStatus {
    /// Both X and Y appear in the same sentence with close proximity.
    DitemukanLangsung,
    /// Both X and Y appear within the configured token window (`±N` tokens).
    DisebutBersama,
    /// Metadata matched or paper was returned, but text is missing/too short to
    /// verify the token window honestly.
    CocokBelumDiperiksa,
    /// No verified co-occurrence evidence found.
    TidakAdaBukti,
}

impl RelationStatus {
    pub fn label_id(self) -> &'static str {
        match self {
            RelationStatus::DitemukanLangsung => "Ditemukan Langsung",
            RelationStatus::DisebutBersama => "Disebut Bersama",
            RelationStatus::CocokBelumDiperiksa => "Cocok, Belum Diperiksa",
            RelationStatus::TidakAdaBukti => "Tidak Ada Bukti",
        }
    }
}

/// Character highlight range inside `RelationEvidence::snippet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub term: String,
    /// `"x"` or `"y"`.
    pub concept: String,
}

/// Evidence record wrapping an existing `Paper` (without modifying `Paper`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RelationEvidence {
    pub status: RelationStatus,
    pub status_label: String,
    pub paper: Paper,
    pub snippet: Option<String>,
    pub highlights: Vec<HighlightSpan>,
    pub token_distance: Option<usize>,
    pub same_sentence: bool,
    /// `"title_abstract"`, `"title_only"`, or `"missing"`.
    pub text_source: String,
    pub matched_x: Vec<String>,
    pub matched_y: Vec<String>,
    pub note: Option<String>,
    /// Lexical concept match score for X (0.0..=1.0).
    #[serde(default)]
    pub similarity_x: f32,
    /// Lexical concept match score for Y (0.0..=1.0).
    #[serde(default)]
    pub similarity_y: f32,
    /// Balanced relevance score (`min` + harmonic blend + proximity bonus, 0.0..=1.0).
    #[serde(default)]
    pub relevance_score: f32,
    /// Optional LLM relation classification (None when offline / no-key).
    #[serde(default)]
    pub classification: Option<crate::relation::classify::RelationClassification>,
}

/// Compute a transparent lexical match score in `0.0..=1.0` for one concept.
fn concept_lexical_score(title_len: usize, tokens: &[Token], matches: &[TermMatch]) -> f32 {
    if matches.is_empty() {
        return 0.0;
    }
    let in_title = matches.iter().any(|m| m.byte_start < title_len);
    let freq_bonus = ((matches.len() as f32).ln_1p() / 2.0).min(0.28);
    let title_bonus = if in_title { 0.30 } else { 0.0 };
    let base = if tokens.is_empty() { 0.42 } else { 0.42 };
    (base + title_bonus + freq_bonus).clamp(0.0, 1.0)
}

/// Compute a balanced combined score so a paper discussing only X strongly
/// does not outrank a paper covering both X and Y.
fn combined_relevance(sim_x: f32, sim_y: f32, token_distance: Option<usize>, same_sentence: bool) -> f32 {
    if sim_x <= 0.0 || sim_y <= 0.0 {
        return (sim_x.max(sim_y) * 0.35).clamp(0.0, 1.0);
    }
    let harmonic = 2.0 * sim_x * sim_y / (sim_x + sim_y);
    let min_side = sim_x.min(sim_y);
    let prox_bonus = match token_distance {
        Some(d) => (1.0 - (d as f32 / 100.0).min(1.0)) * 0.15,
        None => 0.0,
    };
    let sentence_bonus = if same_sentence { 0.08 } else { 0.0 };
    (0.6 * harmonic + 0.4 * min_side + prox_bonus + sentence_bonus).clamp(0.0, 1.0)
}

#[derive(Debug, Clone)]
struct Token {
    text_lower: String,
    byte_start: usize,
    byte_end: usize,
    sentence_id: usize,
}

/// Split text into lowercase alphanumeric tokens while recording byte offsets
/// and sentence index.
fn tokenize_with_offsets(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut sentence_id = 0usize;
    let mut chars = text.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        if matches!(ch, '.' | '!' | '?' | '\n') {
            // Only advance sentence on boundary followed by whitespace or EOF.
            let at_boundary = chars
                .peek()
                .is_none_or(|(_, next)| next.is_whitespace() || ch == '\n');
            if at_boundary {
                sentence_id += 1;
            }
            continue;
        }
        if ch.is_alphanumeric() {
            let start = idx;
            let mut end = idx + ch.len_utf8();
            while let Some((next_idx, next_ch)) = chars.peek().copied() {
                if next_ch.is_alphanumeric() || next_ch == '-' || next_ch == '_' {
                    end = next_idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let slice = &text[start..end];
            tokens.push(Token {
                text_lower: slice.to_lowercase(),
                byte_start: start,
                byte_end: end,
                sentence_id,
            });
        }
    }
    tokens
}

/// Tokenize a search phrase into normalized word tokens.
fn term_to_tokens(term: &str) -> Vec<String> {
    tokenize_with_offsets(term)
        .into_iter()
        .map(|t| t.text_lower)
        .collect()
}

#[derive(Debug, Clone)]
struct TermMatch {
    token_start: usize,
    token_end: usize, // inclusive
    byte_start: usize,
    byte_end: usize,
    sentence_id: usize,
    term: String,
}

/// Find exact token-sequence matches for any alias (word-boundary safe so
/// `"tempe"` will NOT match `"temperature"`, while `"tempeh"` matches as an
/// explicit alias).
fn find_matches(tokens: &[Token], terms: &[String]) -> Vec<TermMatch> {
    let mut matches = Vec::new();
    for term in terms {
        let needle = term_to_tokens(term);
        if needle.is_empty() || needle.len() > tokens.len() {
            continue;
        }
        for start in 0..=tokens.len() - needle.len() {
            let ok = needle
                .iter()
                .enumerate()
                .all(|(offset, part)| tokens[start + offset].text_lower == *part);
            if ok {
                let end = start + needle.len() - 1;
                matches.push(TermMatch {
                    token_start: start,
                    token_end: end,
                    byte_start: tokens[start].byte_start,
                    byte_end: tokens[end].byte_end,
                    sentence_id: tokens[start].sentence_id,
                    term: term.clone(),
                });
            }
        }
    }
    matches
}

/// Compute token distance between two match spans (0 when adjacent/overlapping).
fn span_token_distance(a: &TermMatch, b: &TermMatch) -> usize {
    if a.token_end < b.token_start {
        b.token_start - a.token_end
    } else if b.token_end < a.token_start {
        a.token_start - b.token_end
    } else {
        0
    }
}

/// Find a safe UTF-8 char boundary <= `index`.
fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Find a safe UTF-8 char boundary >= `index`.
fn ceil_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

/// Extract a clean snippet window around the best (X, Y) match pair with exact
/// character offsets for highlighting.
fn build_snippet(
    text: &str,
    mx: &TermMatch,
    my: &TermMatch,
) -> (String, Vec<HighlightSpan>) {
    let min_byte = mx.byte_start.min(my.byte_start);
    let max_byte = mx.byte_end.max(my.byte_end);
    let pad = 90usize;
    let raw_start = min_byte.saturating_sub(pad);
    let raw_end = (max_byte + pad).min(text.len());
    let mut start = floor_char_boundary(text, raw_start);
    let mut end = ceil_char_boundary(text, raw_end);

    // Nudge to word boundaries when trimmed.
    if start > 0
        && let Some(space) = text[start..min_byte].find(' ')
    {
        start += space + 1;
    }
    if end < text.len()
        && let Some(space) = text[max_byte..end].rfind(' ')
    {
        end = max_byte + space;
    }

    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < text.len() { "…" } else { "" };
    let body = &text[start..end];
    let snippet = format!("{prefix}{body}{suffix}");
    let prefix_len = prefix.len();

    let mut highlights = vec![
        HighlightSpan {
            start: prefix_len + (mx.byte_start - start),
            end: prefix_len + (mx.byte_end - start),
            term: mx.term.clone(),
            concept: "x".to_string(),
        },
        HighlightSpan {
            start: prefix_len + (my.byte_start - start),
            end: prefix_len + (my.byte_end - start),
            term: my.term.clone(),
            concept: "y".to_string(),
        },
    ];
    highlights.sort_by_key(|h| h.start);
    (snippet, highlights)
}

/// Evaluate one paper against concept X and Y terms with a `±window_tokens`
/// co-occurrence check.
///
/// Returns `None` if both X and Y appear but are farther apart than the window
/// (separate ends of text — filtered as false positive) or if only one/neither
/// concept is present in available text.
pub fn evaluate_paper(
    paper: &Paper,
    x_terms: &[String],
    y_terms: &[String],
    window_tokens: usize,
) -> Option<RelationEvidence> {
    let title = paper.title.trim();
    let abstract_text = paper.abstract_text.as_deref().map(str::trim).unwrap_or("");

    let (combined, text_source, has_abstract) = match (!title.is_empty(), !abstract_text.is_empty())
    {
        (true, true) => (format!("{title}\n{abstract_text}"), "title_abstract", true),
        (true, false) => (title.to_string(), "title_only", false),
        (false, true) => (abstract_text.to_string(), "abstract_only", true),
        (false, false) => (String::new(), "missing", false),
    };

    if combined.is_empty() {
        return Some(RelationEvidence {
            status: RelationStatus::CocokBelumDiperiksa,
            status_label: RelationStatus::CocokBelumDiperiksa.label_id().to_string(),
            paper: paper.clone(),
            snippet: None,
            highlights: Vec::new(),
            token_distance: None,
            same_sentence: false,
            text_source: text_source.to_string(),
            matched_x: Vec::new(),
            matched_y: Vec::new(),
            note: Some("Metadata cocok tetapi judul/abstrak tidak tersedia untuk diperiksa.".to_string()),
            similarity_x: 0.0,
            similarity_y: 0.0,
            relevance_score: 0.1,
            classification: None,
        });
    }

    let tokens = tokenize_with_offsets(&combined);
    let x_matches = find_matches(&tokens, x_terms);
    let y_matches = find_matches(&tokens, y_terms);
    let sim_x = concept_lexical_score(title.len(), &tokens, &x_matches);
    let sim_y = concept_lexical_score(title.len(), &tokens, &y_matches);

    if x_matches.is_empty() || y_matches.is_empty() {
        // When abstract is missing, the paper may still be a metadata-level match
        // (e.g. matched in full text by provider). Label honestly as unchecked.
        if !has_abstract {
            return Some(RelationEvidence {
                status: RelationStatus::CocokBelumDiperiksa,
                status_label: RelationStatus::CocokBelumDiperiksa.label_id().to_string(),
                paper: paper.clone(),
                snippet: Some(title.to_string()),
                highlights: Vec::new(),
                token_distance: None,
                same_sentence: false,
                text_source: text_source.to_string(),
                matched_x: collect_unique_terms(&x_matches),
                matched_y: collect_unique_terms(&y_matches),
                note: Some("Abstrak tidak tersedia dari sumber; co-occurrence belum dapat diverifikasi.".to_string()),
                similarity_x: sim_x,
                similarity_y: sim_y,
                relevance_score: combined_relevance(sim_x, sim_y, None, false),
                classification: None,
            });
        }
        return None;
    }

    // Choose the closest (X, Y) pair.
    let mut best: Option<(&TermMatch, &TermMatch, usize, bool)> = None;
    for mx in &x_matches {
        for my in &y_matches {
            let dist = span_token_distance(mx, my);
            let same_sentence = mx.sentence_id == my.sentence_id;
            let better = match best {
                None => true,
                Some((_, _, best_dist, best_same)) => {
                    (same_sentence && !best_same)
                        || (same_sentence == best_same && dist < best_dist)
                }
            };
            if better {
                best = Some((mx, my, dist, same_sentence));
            }
        }
    }

    let (mx, my, dist, same_sentence) = best?;
    if dist > window_tokens {
        // False positive guard: X and Y appear at separate ends of the text.
        return None;
    }

    let status = if same_sentence {
        RelationStatus::DitemukanLangsung
    } else {
        RelationStatus::DisebutBersama
    };
    let (snippet, highlights) = build_snippet(&combined, mx, my);
    let relevance_score = combined_relevance(sim_x, sim_y, Some(dist), same_sentence);

    Some(RelationEvidence {
        status,
        status_label: status.label_id().to_string(),
        paper: paper.clone(),
        snippet: Some(snippet),
        highlights,
        token_distance: Some(dist),
        same_sentence,
        text_source: text_source.to_string(),
        matched_x: collect_unique_terms(&x_matches),
        matched_y: collect_unique_terms(&y_matches),
        note: None,
        similarity_x: sim_x,
        similarity_y: sim_y,
        relevance_score,
        classification: None,
    })
}

fn collect_unique_terms(matches: &[TermMatch]) -> Vec<String> {
    let mut out = Vec::new();
    for m in matches {
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&m.term)) {
            out.push(m.term.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Source;

    fn make_paper(title: &str, abstract_text: Option<&str>) -> Paper {
        Paper {
            title: title.to_string(),
            abstract_text: abstract_text.map(str::to_string),
            source: Source::OpenAlex,
            ..Paper::default()
        }
    }

    #[test]
    fn window_boundary_50_passes_and_51_fails() {
        let x_terms = vec!["tempe".to_string()];
        let y_terms = vec!["microbiota".to_string()];

        // Between `tempe` (index 0) and `microbiota` (index 50): 49 filler words -> distance == 50.
        let filler_49 = vec!["word"; 49].join(" ");
        let abs_50 = format!("tempe {filler_49} microbiota.");
        let p50 = make_paper("Study A", Some(&abs_50));
        let ev50 = evaluate_paper(&p50, &x_terms, &y_terms, 50)
            .expect("distance 50 must pass ±50 window");
        assert_eq!(ev50.token_distance, Some(50));
        assert_eq!(ev50.status, RelationStatus::DitemukanLangsung);

        // 50 filler words -> distance == 51 -> must be rejected.
        let filler_50 = vec!["word"; 50].join(" ");
        let abs_51 = format!("tempe {filler_50} microbiota.");
        let p51 = make_paper("Study B", Some(&abs_51));
        assert!(
            evaluate_paper(&p51, &x_terms, &y_terms, 50).is_none(),
            "distance 51 must be rejected outside ±50 window"
        );
    }

    #[test]
    fn cross_sentence_within_window_is_disebut_bersama() {
        let x_terms = vec!["tempe".to_string(), "tempeh".to_string()];
        let y_terms = vec!["microbiota".to_string()];
        let paper = make_paper(
            "Fermented food",
            Some("Participants consumed tempeh daily. After two weeks microbiota diversity increased."),
        );
        let ev = evaluate_paper(&paper, &x_terms, &y_terms, 50).expect("should match");
        assert_eq!(ev.status, RelationStatus::DisebutBersama);
        assert!(!ev.same_sentence);
        assert_eq!(ev.matched_x, vec!["tempeh".to_string()]);
        assert_eq!(ev.matched_y, vec!["microbiota".to_string()]);
        let snippet = ev.snippet.expect("snippet present");
        for span in ev.highlights {
            let sliced = &snippet[span.start..span.end];
            assert!(sliced.eq_ignore_ascii_case(&span.term));
        }
    }

    #[test]
    fn alias_word_boundary_avoids_substring_false_positive() {
        let x_terms = vec!["tempe".to_string()];
        let y_terms = vec!["microbiota".to_string()];
        let paper = make_paper(
            "Thermal study",
            Some("High temperature alters gut microbiota composition."),
        );
        assert!(
            evaluate_paper(&paper, &x_terms, &y_terms, 50).is_none(),
            "tempe must not match substring inside temperature"
        );
    }

    #[test]
    fn missing_abstract_is_reported_as_cocok_belum_diperiksa() {
        let x_terms = vec!["tempe".to_string()];
        let y_terms = vec!["microbiota".to_string()];
        let paper = make_paper("A study on fermented foods", None);
        let ev = evaluate_paper(&paper, &x_terms, &y_terms, 50).expect("unchecked returned");
        assert_eq!(ev.status, RelationStatus::CocokBelumDiperiksa);
        assert_eq!(ev.status_label, "Cocok, Belum Diperiksa");
    }
}

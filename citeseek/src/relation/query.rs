// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Source-specific query builder for X & Y Relation Finder (Closed LBD).
//!
//! Each of CiteSeek's 8 sources has different query parser quirks. Keeping all
//! syntax formatting here ensures regular search clients stay untouched.

use crate::models::Source;

/// All 8 CiteSeek literature sources, including local OAI-PMH (`jurnal_bsi`).
pub const RELATION_SOURCES: &[Source] = &[
    Source::OpenAlex,
    Source::Crossref,
    Source::SemanticScholar,
    Source::Arxiv,
    Source::PubMed,
    Source::EuropePmc,
    Source::Doaj,
    Source::JurnalBsi,
];

/// Default proximity value used for provider-side proximity syntax (PubMed).
pub const DEFAULT_PROVIDER_PROXIMITY: usize = 15;

/// Execution plan for a single source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelationQueryPlan {
    /// One or more query strings to send directly to the source client.
    Queries(Vec<String>),
    /// Local OAI-PMH SQLite search (`LIKE ... AND ...`, max 6 tokens): search
    /// each cleaned X term and Y term separately without boolean operators or
    /// quotes, then intersect matching records locally.
    LocalIntersect {
        x_terms: Vec<String>,
        y_terms: Vec<String>,
    },
}

/// Normalize and deduplicate a primary concept together with its aliases.
pub fn collect_terms(primary: &str, aliases: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() {
            return;
        }
        let lower = cleaned.to_lowercase();
        if !out.iter().any(|existing| existing.to_lowercase() == lower) {
            out.push(cleaned);
        }
    };
    push(primary);
    for alias in aliases {
        push(alias);
    }
    out
}

/// A lightweight Indonesian signal used when routing mixed manual/LLM aliases.
/// Unknown terms are treated as suitable for international English indexes.
pub fn looks_indonesian(term: &str) -> bool {
    const INDONESIAN_WORDS: &[&str] = &[
        "adalah", "akan", "agar", "antara", "atau", "bahwa", "belajar", "berbasis",
        "dalam", "dan", "dapat", "dari", "depresi", "dengan", "di", "kecemasan",
        "kesehatan", "motivasi", "pada", "pengaruh", "penelitian", "penggunaan",
        "perilaku", "retensi", "serta", "tidak", "tidur", "untuk", "yang", "tempe",
    ];
    term.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .any(|word| {
            INDONESIAN_WORDS.contains(&word)
                || word.ends_with("nya")
                || word.ends_with("lah")
                || word.ends_with("kah")
        })
}

/// Return the first alias that appears suitable for English-language indexes.
pub fn best_english_alias(aliases: &[String]) -> Option<&str> {
    aliases
        .iter()
        .find(|alias| !looks_indonesian(alias) && !alias.trim().is_empty())
        .map(String::as_str)
}

fn terms_for_language(primary: &str, aliases: &[String], english: bool) -> Vec<String> {
    collect_terms(primary, aliases)
        .into_iter()
        .filter(|term| looks_indonesian(term) != english)
        .collect()
}

fn free_text_pair(
    x: &str,
    y: &str,
    ax: &[String],
    ay: &[String],
    include_english: bool,
) -> Vec<String> {
    let en_x = best_english_alias(ax)
        .map(strip_quotes)
        .filter(|term| !term.is_empty())
        .unwrap_or_else(|| strip_quotes(x));
    let en_y = best_english_alias(ay)
        .map(strip_quotes)
        .filter(|term| !term.is_empty())
        .unwrap_or_else(|| strip_quotes(y));
    let original = format!("{} {}", strip_quotes(x), strip_quotes(y));
    let mut queries = Vec::new();
    if include_english
        && (best_english_alias(ax).is_some() || best_english_alias(ay).is_some())
        && !en_x.is_empty()
        && !en_y.is_empty()
    {
        queries.push(format!("{en_x} {en_y}"));
    }
    if !original.trim().is_empty() {
        queries.push(original);
    }
    let mut seen = std::collections::HashSet::new();
    queries.retain(|query| seen.insert(query.to_lowercase()));
    queries
}

fn id_alias_pair(ax: &[String], ay: &[String]) -> Option<(String, String)> {
    let ix = ax.iter().find(|a| looks_indonesian(a))?;
    let iy = ay.iter().find(|a| looks_indonesian(a))?;
    Some((strip_quotes(ix), strip_quotes(iy)))
}

/// Sanitize a term for safe inclusion inside quotes or boolean expressions.
fn strip_quotes(term: &str) -> String {
    term.replace(['"', '\'', '(', ')'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quote multi-word phrases while leaving single tokens bare.
fn format_boolean_term(term: &str) -> String {
    let cleaned = strip_quotes(term);
    if cleaned.contains(' ') {
        format!("\"{cleaned}\"")
    } else {
        cleaned
    }
}

/// Format an OR-group for standard boolean APIs (OpenAlex, Europe PMC).
fn format_or_group(terms: &[String]) -> String {
    let parts: Vec<String> = terms.iter().map(|t| format_boolean_term(t)).collect();
    if parts.len() == 1 {
        parts[0].clone()
    } else {
        parts.join(" OR ")
    }
}

/// Make a query safe for DOAJ's `/api/v4/search/articles/{query}` path segment:
/// remove path separators, URL control chars, quotes, and proximity tildes.
fn sanitize_doaj_term(term: &str) -> String {
    term.chars()
        .map(|ch| match ch {
            '/' | '\\' | '?' | '#' | '%' | '~' | '"' | '\'' | '(' | ')' | '[' | ']' => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Clean a term for local OAI-PMH `LIKE` search: strip boolean syntax and
/// punctuation so `OR` or quotes are never searched as literal substrings.
fn sanitize_local_term(term: &str) -> String {
    term.chars()
        .map(|ch| match ch {
            '"' | '\'' | '(' | ')' | '[' | ']' | '~' | '/' | '\\' => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .filter(|tok| !matches!(*tok, "AND" | "OR" | "NOT"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Build the query plan for a given source.
pub fn build_query_plan(
    source: Source,
    x: &str,
    y: &str,
    aliases_x: &[String],
    aliases_y: &[String],
    proximity: Option<usize>,
) -> RelationQueryPlan {
    let x_terms = collect_terms(x, aliases_x);
    let y_terms = collect_terms(y, aliases_y);
    if x_terms.is_empty() || y_terms.is_empty() {
        return RelationQueryPlan::Queries(Vec::new());
    }
    let x_en = terms_for_language(x, aliases_x, true);
    let y_en = terms_for_language(y, aliases_y, true);
    let x_en = if x_en.is_empty() {
        vec![x.to_string()]
    } else {
        x_en
    };
    let y_en = if y_en.is_empty() {
        vec![y.to_string()]
    } else {
        y_en
    };

    match source {
        // OpenAlex supports boolean AND/OR and quoted phrases on `/works?search=`.
        Source::OpenAlex => {
            let group_x = format_or_group(&x_en);
            let group_y = format_or_group(&y_en);
            let mut queries = vec![format!("({group_x}) AND ({group_y})")];
            queries.push(format!(
                "({}) AND ({})",
                format_boolean_term(x),
                format_boolean_term(y)
            ));
            if let Some((ix, iy)) = id_alias_pair(aliases_x, aliases_y) {
                queries.push(format!(
                    "({}) AND ({})",
                    format_boolean_term(&ix),
                    format_boolean_term(&iy)
                ));
            }
            RelationQueryPlan::Queries(queries)
        }

        // PubMed supports boolean [tiab] plus proximity syntax `"x y"[tiab]:~N`.
        Source::PubMed => {
            let pubmed_group = |terms: &[String]| -> String {
                terms
                    .iter()
                    .map(|t| format!("{}[tiab]", format_boolean_term(t)))
                    .collect::<Vec<_>>()
                    .join(" OR ")
            };
            let boolean_query = format!("({}) AND ({})", pubmed_group(&x_en), pubmed_group(&y_en));
            let mut queries = vec![boolean_query];
            if let Some(n) = proximity.filter(|n| *n > 0) {
                queries.push(format!("\"{} {}\"[tiab]:~{n}", x_en[0], y_en[0]));
            }
            RelationQueryPlan::Queries(queries)
        }

        // Europe PMC supports boolean AND/OR and quoted phrases.
        Source::EuropePmc => {
            let group_x = format_or_group(&x_en);
            let group_y = format_or_group(&y_en);
            RelationQueryPlan::Queries(vec![format!("({group_x}) AND ({group_y})")])
        }

        // Semantic Scholar `/graph/v1/paper/search` expects natural text; do
        // not force boolean or proximity operators.
        Source::SemanticScholar => {
            RelationQueryPlan::Queries(free_text_pair(x, y, aliases_x, aliases_y, true))
        }

        // arXiv client prepends `all:` directly to `query`. Wrap the entire
        // boolean expression in parentheses so OR/AND never escape the `all:`
        // field prefix.
        Source::Arxiv => {
            let group_x = format_or_group(&x_en);
            let group_y = format_or_group(&y_en);
            RelationQueryPlan::Queries(vec![format!("(({group_x}) AND ({group_y}))")])
        }

        // DOAJ appends query as a URL path segment (`/search/articles/{query}`).
        // Keep it free of `/`, quotes, `~`, and other path-breaking chars.
        Source::Doaj => {
            let mut queries = free_text_pair(x, y, aliases_x, aliases_y, true);
            if let Some((ix, iy)) = id_alias_pair(aliases_x, aliases_y) {
                queries.push(format!("{ix} {iy}"));
            }
            queries = queries
                .into_iter()
                .map(|q| {
                    q.split_whitespace()
                        .map(sanitize_doaj_term)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            queries.dedup();
            RelationQueryPlan::Queries(queries)
        }

        // Crossref REST `/works?query=` is free-text; strict filtering happens
        // locally in `evidence.rs`.
        Source::Crossref => {
            RelationQueryPlan::Queries(free_text_pair(x, y, aliases_x, aliases_y, true))
        }

        // Local OAI-PMH index (`oai_pmh::search_local_records`) splits on
        // whitespace and ANDs up to 6 LIKE clauses. Never pass `OR` or quotes;
        // run clean per-alias queries and intersect locally.
        Source::JurnalBsi => {
            let clean_x: Vec<String> = x_terms
                .iter()
                .map(|t| sanitize_local_term(t))
                .filter(|t| !t.is_empty())
                .collect();
            let clean_y: Vec<String> = y_terms
                .iter()
                .map(|t| sanitize_local_term(t))
                .filter(|t| !t.is_empty())
                .collect();
            RelationQueryPlan::LocalIntersect {
                x_terms: clean_x,
                y_terms: clean_y,
            }
        }

        Source::Upload => RelationQueryPlan::Queries(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aliases(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn detects_common_indonesian_concepts_without_matching_english_substrings() {
        for term in ["depresi", "kecemasan", "tidur", "tempe", "motivasi"] {
            assert!(looks_indonesian(term), "{term} should be detected as Indonesian");
        }
        assert!(!looks_indonesian("penguin"));
        assert_eq!(best_english_alias(&aliases(&["kecemasan", "anxiety"])), Some("anxiety"));
    }

    #[test]
    fn golden_queries_for_all_eight_sources() {
        let ax = aliases(&["tempeh"]);
        let ay = aliases(&["gut microbiome"]);

        assert_eq!(
            build_query_plan(Source::OpenAlex, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "(tempeh) AND (microbiota OR \"gut microbiome\")".to_string(),
                "(tempe) AND (microbiota)".to_string()
            ])
        );

        assert_eq!(
            build_query_plan(Source::PubMed, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "(tempeh[tiab]) AND (microbiota[tiab] OR \"gut microbiome\"[tiab])"
                    .to_string(),
                "\"tempeh microbiota\"[tiab]:~15".to_string(),
            ])
        );

        assert_eq!(
            build_query_plan(Source::EuropePmc, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "(tempeh) AND (microbiota OR \"gut microbiome\")".to_string()
            ])
        );

        assert_eq!(
            build_query_plan(
                Source::SemanticScholar,
                "tempe",
                "microbiota",
                &ax,
                &ay,
                Some(15)
            ),
            RelationQueryPlan::Queries(vec![
                "tempeh gut microbiome".to_string(),
                "tempe microbiota".to_string()
            ])
        );

        assert_eq!(
            build_query_plan(Source::Arxiv, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "((tempeh) AND (microbiota OR \"gut microbiome\"))".to_string()
            ])
        );

        assert_eq!(
            build_query_plan(
                Source::Doaj,
                "tempe/ferment",
                "\"microbiota\"~5",
                &[],
                &[],
                Some(15)
            ),
            RelationQueryPlan::Queries(vec!["tempe ferment microbiota 5".to_string()])
        );

        assert_eq!(
            build_query_plan(Source::Crossref, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "tempeh gut microbiome".to_string(),
                "tempe microbiota".to_string()
            ])
        );

        assert_eq!(
            build_query_plan(Source::JurnalBsi, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::LocalIntersect {
                x_terms: vec!["tempe".to_string(), "tempeh".to_string()],
                y_terms: vec!["microbiota".to_string(), "gut microbiome".to_string()],
            }
        );
    }

    #[test]
    fn free_text_providers_send_best_english_alias_and_original_pair_once() {
        let ax = aliases(&["kecemasan", "anxiety"]);
        let ay = aliases(&["tidur", "sleep disorder"]);
        let expected = RelationQueryPlan::Queries(vec![
            "anxiety sleep disorder".to_string(),
            "kecemasan tidur".to_string(),
        ]);

        for source in [Source::SemanticScholar, Source::Doaj, Source::Crossref] {
            assert_eq!(
                build_query_plan(source, "kecemasan", "tidur", &ax, &ay, None),
                expected,
                "unexpected bilingual query plan for {source:?}"
            );
        }
    }

    #[test]
    fn free_text_providers_fall_back_to_original_when_english_alias_is_absent() {
        let ax = aliases(&["kecemasan"]);
        let ay = aliases(&["tidur"]);
        let expected = RelationQueryPlan::Queries(vec!["kecemasan tidur".to_string()]);

        for source in [Source::SemanticScholar, Source::Doaj, Source::Crossref] {
            assert_eq!(
                build_query_plan(source, "kecemasan", "tidur", &ax, &ay, None),
                expected,
                "unexpected fallback query plan for {source:?}"
            );
        }
    }
}

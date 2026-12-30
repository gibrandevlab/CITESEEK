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
    let primary_x = strip_quotes(&x_terms[0]);
    let primary_y = strip_quotes(&y_terms[0]);

    match source {
        // OpenAlex supports boolean AND/OR and quoted phrases on `/works?search=`.
        Source::OpenAlex => {
            let group_x = format_or_group(&x_terms);
            let group_y = format_or_group(&y_terms);
            RelationQueryPlan::Queries(vec![format!("({group_x}) AND ({group_y})")])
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
            let boolean_query = format!(
                "({}) AND ({})",
                pubmed_group(&x_terms),
                pubmed_group(&y_terms)
            );
            let mut queries = vec![boolean_query];
            if let Some(n) = proximity.filter(|n| *n > 0) {
                queries.push(format!("\"{primary_x} {primary_y}\"[tiab]:~{n}"));
            }
            RelationQueryPlan::Queries(queries)
        }

        // Europe PMC supports boolean AND/OR and quoted phrases.
        Source::EuropePmc => {
            let group_x = format_or_group(&x_terms);
            let group_y = format_or_group(&y_terms);
            RelationQueryPlan::Queries(vec![format!("({group_x}) AND ({group_y})")])
        }

        // Semantic Scholar `/graph/v1/paper/search` expects natural text; do
        // not force boolean or proximity operators.
        Source::SemanticScholar => {
            RelationQueryPlan::Queries(vec![format!("{primary_x} {primary_y}")])
        }

        // arXiv client prepends `all:` directly to `query`. Wrap the entire
        // boolean expression in parentheses so OR/AND never escape the `all:`
        // field prefix.
        Source::Arxiv => {
            let group_x = format_or_group(&x_terms);
            let group_y = format_or_group(&y_terms);
            RelationQueryPlan::Queries(vec![format!("(({group_x}) AND ({group_y}))")])
        }

        // DOAJ appends query as a URL path segment (`/search/articles/{query}`).
        // Keep it free of `/`, quotes, `~`, and other path-breaking chars.
        Source::Doaj => {
            let safe_x = sanitize_doaj_term(&primary_x);
            let safe_y = sanitize_doaj_term(&primary_y);
            RelationQueryPlan::Queries(vec![format!("{safe_x} {safe_y}")])
        }

        // Crossref REST `/works?query=` is free-text; strict filtering happens
        // locally in `evidence.rs`.
        Source::Crossref => {
            RelationQueryPlan::Queries(vec![format!("{primary_x} {primary_y}")])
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
    fn golden_queries_for_all_eight_sources() {
        let ax = aliases(&["tempeh"]);
        let ay = aliases(&["gut microbiome"]);

        assert_eq!(
            build_query_plan(Source::OpenAlex, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "(tempe OR tempeh) AND (microbiota OR \"gut microbiome\")".to_string()
            ])
        );

        assert_eq!(
            build_query_plan(Source::PubMed, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "(tempe[tiab] OR tempeh[tiab]) AND (microbiota[tiab] OR \"gut microbiome\"[tiab])"
                    .to_string(),
                "\"tempe microbiota\"[tiab]:~15".to_string(),
            ])
        );

        assert_eq!(
            build_query_plan(Source::EuropePmc, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "(tempe OR tempeh) AND (microbiota OR \"gut microbiome\")".to_string()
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
            RelationQueryPlan::Queries(vec!["tempe microbiota".to_string()])
        );

        assert_eq!(
            build_query_plan(Source::Arxiv, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::Queries(vec![
                "((tempe OR tempeh) AND (microbiota OR \"gut microbiome\"))".to_string()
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
            RelationQueryPlan::Queries(vec!["tempe microbiota".to_string()])
        );

        assert_eq!(
            build_query_plan(Source::JurnalBsi, "tempe", "microbiota", &ax, &ay, Some(15)),
            RelationQueryPlan::LocalIntersect {
                x_terms: vec!["tempe".to_string(), "tempeh".to_string()],
                y_terms: vec!["microbiota".to_string(), "gut microbiome".to_string()],
            }
        );
    }
}

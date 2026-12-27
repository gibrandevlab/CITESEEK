// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Wired into search endpoints in later milestones.

use std::collections::HashMap;

use crate::models::{Filters, Paper};

/// Normalize a DOI for deduplication: trim, lowercase, and strip resolver
/// prefixes such as `https://doi.org/`.
pub fn normalize_doi(raw: &str) -> Option<String> {
    let mut value = raw.trim().to_lowercase();
    for prefix in [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
        "doi:",
    ] {
        if let Some(rest) = value.strip_prefix(prefix) {
            value = rest.trim().to_string();
            break;
        }
    }
    if value.is_empty() { None } else { Some(value) }
}

/// Normalize a title for deduplication: lowercase, keep alphanumerics, and
/// collapse every other run of characters to one space.
pub fn normalized_title(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

fn merge_paper(target: &mut Paper, source: Paper) {
    if target.title.trim().is_empty() {
        target.title = source.title;
    }
    if target.authors.is_empty() {
        target.authors = source.authors;
    }
    if target.journal.is_none() {
        target.journal = source.journal;
    }
    if target.year.is_none() {
        target.year = source.year;
    }
    if target.doi.is_none() {
        target.doi = source.doi;
    }
    if target.abstract_text.is_none() {
        target.abstract_text = source.abstract_text;
    }
    if target.pdf_url.is_none() {
        target.pdf_url = source.pdf_url;
    }
    if target.url.is_none() {
        target.url = source.url;
    }
    if let Some(count) = source.cited_by_count {
        target.cited_by_count = Some(target.cited_by_count.map_or(count, |old| old.max(count)));
    }
    target.is_preprint = target.is_preprint || source.is_preprint;
    target.abstract_only = target.abstract_only && source.abstract_only;
    if target.file_hash.is_none() {
        target.file_hash = source.file_hash;
    }
    if target.id.is_none() {
        target.id = source.id;
    }
    if target.language.is_none() {
        target.language = source.language;
    }
}

/// Deduplicate by lowercase DOI first, then by normalized title, keeping the
/// first paper and filling empty fields from later duplicates.
pub fn dedupe_papers(papers: Vec<Paper>) -> Vec<Paper> {
    let mut result: Vec<Paper> = Vec::new();
    let mut by_doi: HashMap<String, usize> = HashMap::new();
    let mut by_title: HashMap<String, usize> = HashMap::new();

    for paper in papers {
        let doi_key = paper.doi.as_deref().and_then(normalize_doi);
        let title_key = normalized_title(&paper.title);
        let existing = doi_key
            .as_ref()
            .and_then(|key| by_doi.get(key).copied())
            .or_else(|| {
                if title_key.is_empty() {
                    None
                } else {
                    by_title.get(&title_key).copied()
                }
            });

        if let Some(index) = existing {
            merge_paper(&mut result[index], paper);
            if let Some(doi) = result[index].doi.as_deref().and_then(normalize_doi) {
                by_doi.insert(doi, index);
            }
            let merged_title = normalized_title(&result[index].title);
            if !merged_title.is_empty() {
                by_title.insert(merged_title, index);
            }
        } else {
            let index = result.len();
            if let Some(doi) = doi_key {
                by_doi.insert(doi, index);
            }
            if !title_key.is_empty() {
                by_title.insert(title_key, index);
            }
            result.push(paper);
        }
    }
    result
}

/// Check one paper against the local filters. Missing years fail a year
/// filter because the constraint cannot be verified.
pub fn passes_filters(paper: &Paper, filters: &Filters) -> bool {
    if let Some(from) = filters.year_from
        && paper.year.is_none_or(|year| year < from)
    {
        return false;
    }
    if let Some(to) = filters.year_to
        && paper.year.is_none_or(|year| year > to)
    {
        return false;
    }
    if filters.journal_only && paper.is_preprint {
        return false;
    }
    if filters.pdf_available && !paper.pdf_available() {
        return false;
    }
    if let Some(language) = filters
        .language
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && paper
            .language
            .as_deref()
            .is_none_or(|value| !value.eq_ignore_ascii_case(language))
    {
        return false;
    }
    true
}

pub fn apply_filters(papers: &mut Vec<Paper>, filters: &Filters) {
    papers.retain(|paper| passes_filters(paper, filters));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(title: &str, doi: Option<&str>) -> Paper {
        Paper {
            title: title.to_string(),
            doi: doi.map(str::to_string),
            ..Paper::default()
        }
    }

    #[test]
    fn normalize_doi_strips_resolver_and_lowercases() {
        assert_eq!(
            normalize_doi("https://doi.org/10.1000/ABC"),
            Some("10.1000/abc".to_string())
        );
        assert_eq!(normalize_doi("doi:10.1/X"), Some("10.1/x".to_string()));
        assert_eq!(normalize_doi("   "), None);
    }

    #[test]
    fn dedupe_by_doi_merges_missing_fields() {
        let mut first = paper("First title", Some("https://doi.org/10.1/ABC"));
        first.journal = Some("Journal A".to_string());
        let mut second = paper("Different title", Some("10.1/abc"));
        second.pdf_url = Some("https://example.org/paper.pdf".to_string());
        second.year = Some(2024);

        let result = dedupe_papers(vec![first, second]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].title, "First title");
        assert_eq!(result[0].journal.as_deref(), Some("Journal A"));
        assert_eq!(
            result[0].pdf_url.as_deref(),
            Some("https://example.org/paper.pdf")
        );
        assert_eq!(result[0].year, Some(2024));
    }

    #[test]
    fn dedupe_by_normalized_title_handles_case_and_punctuation() {
        let mut second = paper("Deep Learning: A Survey!", None);
        second.authors = vec!["A. Author".to_string()];
        let result = dedupe_papers(vec![
            paper("deep learning — a survey", None),
            second,
            paper("Unrelated paper", None),
        ]);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].authors, vec!["A. Author".to_string()]);
    }

    #[test]
    fn filters_enforce_years_preprint_and_pdf() {
        let mut old = paper("Old", Some("10.1/old"));
        old.year = Some(2010);
        let mut new = paper("New", Some("10.1/new"));
        new.year = Some(2024);
        new.pdf_url = Some("https://example.org/new.pdf".to_string());
        let mut preprint = paper("Preprint", Some("10.1/pre"));
        preprint.year = Some(2024);
        preprint.is_preprint = true;
        preprint.pdf_url = Some("https://example.org/pre.pdf".to_string());
        let mut no_pdf = paper("No PDF", Some("10.1/nopdf"));
        no_pdf.year = Some(2024);

        let filters = Filters {
            year_from: Some(2020),
            year_to: Some(2024),
            journal_only: true,
            pdf_available: true,
            language: None,
            category: None,
        };
        let mut papers = vec![old, new, preprint, no_pdf];
        apply_filters(&mut papers, &filters);
        assert_eq!(papers.len(), 1);
        assert_eq!(papers[0].title, "New");
    }

    #[test]
    fn year_filter_excludes_unknown_year() {
        let mut papers = vec![paper("Unknown year", None)];
        apply_filters(
            &mut papers,
            &Filters {
                year_from: Some(2000),
                ..Filters::default()
            },
        );
        assert!(papers.is_empty());
    }
}

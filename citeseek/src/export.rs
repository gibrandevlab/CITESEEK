// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use crate::errors::AppError;
use crate::models::Paper;

/// Supported citation export formats. All output is generated from stored
/// metadata in Rust; the LLM is never involved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Apa,
    Ieee,
    Bibtex,
}

impl ExportFormat {
    pub fn parse(raw: &str) -> Result<Self, AppError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "apa" => Ok(ExportFormat::Apa),
            "ieee" => Ok(ExportFormat::Ieee),
            "bibtex" | "bib" => Ok(ExportFormat::Bibtex),
            other => Err(AppError::BadRequest(format!(
                "format ekspor \"{other}\" tidak dikenal; gunakan apa, ieee, atau bibtex"
            ))),
        }
    }

}

fn clean(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn clean_option(value: &Option<String>) -> Option<String> {
    value.as_deref().and_then(clean)
}

fn split_author(name: &str) -> (String, String) {
    let trimmed = name.trim();
    // Sources use two main shapes:
    //  - "Given Family" (OpenAlex, Crossref, Semantic Scholar, arXiv, PubMed)
    //  - "Family, Given" (OJS/UBSI OAI, normalized Europe PMC authors)
    // plus the Europe PMC legacy shape "Family Initials". Handle them all so
    // APA/IEEE do not swap family and given names.
    if let Some((family, given)) = trimmed.split_once(',') {
        let family = family.trim();
        let given = given.trim();
        if !family.is_empty() {
            return (family.to_string(), given.to_string());
        }
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if let Some((last, rest)) = tokens.split_last() {
        if !rest.is_empty() && looks_like_initials(last) {
            return (rest.join(" "), (*last).to_string());
        }
        return ((*last).to_string(), rest.join(" "));
    }
    (String::new(), String::new())
}

/// Compact uppercase initials such as "HR", "J.A.", or "J" — the shape used by
/// Europe PMC's `authorString` ("Tizhoosh HR").
fn looks_like_initials(token: &str) -> bool {
    let mut letters = 0usize;
    for ch in token.chars() {
        if ch == '.' {
            continue;
        }
        if !ch.is_alphabetic() || !ch.is_uppercase() {
            return false;
        }
        letters += 1;
    }
    (1..=4).contains(&letters)
}

fn initials(given: &str) -> String {
    let mut letters: Vec<char> = Vec::new();
    for part in given.split_whitespace() {
        let cleaned = part.trim_matches('.');
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.contains('.') {
            for segment in cleaned.split('.') {
                if let Some(ch) = segment.chars().find(|ch| ch.is_alphabetic()) {
                    letters.push(ch);
                }
            }
        } else if (1..=4).contains(&cleaned.chars().count())
            && cleaned.chars().all(|ch| ch.is_uppercase())
        {
            // Already compact initials ("HR") – expand to "H. R.".
            letters.extend(cleaned.chars().filter(|ch| ch.is_alphabetic()));
        } else if let Some(ch) = cleaned.chars().find(|ch| ch.is_alphabetic()) {
            letters.push(ch);
        }
    }
    letters
        .into_iter()
        .map(|ch| format!("{}.", ch.to_uppercase()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `Surname, G. I.` form used by APA reference lists.
fn apa_author(name: &str) -> String {
    let (family, given) = split_author(name);
    if family.is_empty() {
        return String::new();
    }
    let initials = initials(&given);
    if initials.is_empty() {
        family
    } else {
        format!("{family}, {initials}")
    }
}

/// `G. I. Surname` form used by IEEE reference lists.
fn ieee_author(name: &str) -> String {
    let (family, given) = split_author(name);
    if family.is_empty() {
        return String::new();
    }
    let initials = initials(&given);
    if initials.is_empty() {
        family
    } else {
        format!("{initials} {family}")
    }
}

fn format_apa_authors(authors: &[String]) -> Option<String> {
    let names: Vec<String> = authors
        .iter()
        .filter_map(|name| clean(name))
        .map(|name| apa_author(&name))
        .filter(|name| !name.is_empty())
        .collect();
    match names.len() {
        0 => None,
        1 => Some(names[0].clone()),
        2 => Some(format!("{}, & {}", names[0], names[1])),
        _ => {
            let (last, rest) = names.split_last()?;
            let mut joined = rest.join(", ");
            if !joined.is_empty() {
                joined.push_str(", & ");
            }
            joined.push_str(last);
            Some(joined)
        }
    }
}

fn format_ieee_authors(authors: &[String]) -> Option<String> {
    let names: Vec<String> = authors
        .iter()
        .filter_map(|name| clean(name))
        .map(|name| ieee_author(&name))
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

fn doi_url(doi: &str) -> String {
    let trimmed = doi.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("https://doi.org/{trimmed}")
    }
}

fn apa_entry(paper: &Paper) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(authors) = format_apa_authors(&paper.authors) {
        let year = paper
            .year
            .map(|year| year.to_string())
            .unwrap_or_else(|| "n.d.".to_string());
        parts.push(format!("{authors} ({year})."));
    } else if let Some(year) = paper.year {
        parts.push(format!("({year})."));
    }
    if let Some(title) = clean(&paper.title) {
        let title = if title.ends_with('.') || title.ends_with('?') || title.ends_with('!') {
            title
        } else {
            format!("{title}.")
        };
        parts.push(title);
    }
    if let Some(journal) = clean_option(&paper.journal) {
        let journal = if journal.ends_with('.') {
            journal
        } else {
            format!("{journal}.")
        };
        parts.push(journal);
    }
    if let Some(doi) = clean_option(&paper.doi) {
        parts.push(doi_url(&doi));
    } else if let Some(url) = clean_option(&paper.url) {
        parts.push(url);
    }
    parts.join(" ")
}

fn ieee_entry(paper: &Paper, index: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(authors) = format_ieee_authors(&paper.authors) {
        parts.push(authors);
    }
    if let Some(title) = clean(&paper.title) {
        parts.push(format!("\"{title}\""));
    }
    let mut tail: Vec<String> = Vec::new();
    if let Some(journal) = clean_option(&paper.journal) {
        tail.push(journal);
    }
    if let Some(year) = paper.year {
        tail.push(year.to_string());
    }
    if let Some(doi) = clean_option(&paper.doi) {
        tail.push(format!("doi: {doi}"));
    }
    if !tail.is_empty() {
        parts.push(tail.join(", "));
    }
    let body = parts.join(", ");
    if body.is_empty() {
        format!("[{index}]")
    } else if body.ends_with('.') {
        format!("[{index}] {body}")
    } else {
        format!("[{index}] {body}.")
    }
}

fn bibtex_key(paper: &Paper, used: &mut Vec<String>) -> String {
    let family = paper
        .authors
        .first()
        .and_then(|name| clean(name))
        .map(|name| split_author(&name).0)
        .unwrap_or_default();
    let family: String = family
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    let year = paper
        .year
        .map(|year| year.to_string())
        .unwrap_or_default();
    let word = paper
        .title
        .split_whitespace()
        .find(|word| {
            word.chars()
                .any(|ch| ch.is_ascii_alphanumeric())
        })
        .map(|word| {
            word.chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let base = format!("{family}{year}{word}");
    let base = if base.is_empty() {
        "paper".to_string()
    } else {
        base
    };
    let mut key = base.clone();
    let mut suffix = 1usize;
    while used.iter().any(|existing| existing == &key) {
        suffix += 1;
        key = format!("{base}{suffix}");
    }
    used.push(key.clone());
    key
}

fn bibtex_escape(value: &str) -> String {
    value.replace('{', "\\{").replace('}', "\\}")
}

fn bibtex_entry(paper: &Paper, used_keys: &mut Vec<String>) -> String {
    let key = bibtex_key(paper, used_keys);
    let entry_type = if clean_option(&paper.journal).is_some() {
        "article"
    } else {
        "misc"
    };
    let mut fields: Vec<(String, String)> = Vec::new();
    let authors: Vec<String> = paper
        .authors
        .iter()
        .filter_map(|name| clean(name))
        .collect();
    if !authors.is_empty() {
        fields.push(("author".to_string(), authors.join(" and ")));
    }
    if let Some(title) = clean(&paper.title) {
        fields.push(("title".to_string(), title));
    }
    if let Some(journal) = clean_option(&paper.journal) {
        fields.push(("journal".to_string(), journal));
    }
    if let Some(year) = paper.year {
        fields.push(("year".to_string(), year.to_string()));
    }
    if let Some(doi) = clean_option(&paper.doi) {
        fields.push(("doi".to_string(), doi));
    } else if let Some(url) = clean_option(&paper.url) {
        fields.push(("url".to_string(), url));
    }
    let body = fields
        .into_iter()
        .map(|(name, value)| {
            let escaped = bibtex_escape(&value);
            if name == "title" {
                format!("  title = {{{{{escaped}}}}}")
            } else {
                format!("  {name} = {{{escaped}}}")
            }
        })
        .collect::<Vec<_>>()
        .join(",\n");
    if body.is_empty() {
        format!("@{entry_type}{{{key},\n}}")
    } else {
        format!("@{entry_type}{{{key},\n{body}\n}}")
    }
}

/// Render one or more papers in the requested citation format. Missing fields
/// are omitted instead of being printed as placeholders.
pub fn export_citations(papers: &[Paper], format: ExportFormat) -> String {
    match format {
        ExportFormat::Apa => papers
            .iter()
            .map(apa_entry)
            .filter(|entry| !entry.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        ExportFormat::Ieee => papers
            .iter()
            .enumerate()
            .map(|(index, paper)| ieee_entry(paper, index + 1))
            .collect::<Vec<_>>()
            .join("\n"),
        ExportFormat::Bibtex => {
            let mut used = Vec::new();
            papers
                .iter()
                .map(|paper| bibtex_entry(paper, &mut used))
                .collect::<Vec<_>>()
                .join("\n\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Source;

    fn paper() -> Paper {
        Paper {
            id: Some("p1".to_string()),
            title: "Caffeine and working memory".to_string(),
            authors: vec!["Ana Rahma".to_string(), "Budi Santoso".to_string()],
            journal: Some("Journal of Tests".to_string()),
            year: Some(2024),
            doi: Some("10.1234/abc".to_string()),
            source: Source::OpenAlex,
            ..Paper::default()
        }
    }

    #[test]
    fn format_parsing_accepts_known_formats() {
        assert_eq!(ExportFormat::parse("APA").unwrap(), ExportFormat::Apa);
        assert_eq!(ExportFormat::parse("ieee").unwrap(), ExportFormat::Ieee);
        assert_eq!(ExportFormat::parse("bib").unwrap(), ExportFormat::Bibtex);
        assert!(ExportFormat::parse("docx").is_err());
    }

    #[test]
    fn apa_includes_metadata_and_omits_missing_fields() {
        let mut p = paper();
        let text = export_citations(&[p.clone()], ExportFormat::Apa);
        assert!(text.contains("Rahma, A., & Santoso, B. (2024)."));
        assert!(text.contains("Caffeine and working memory."));
        assert!(text.contains("Journal of Tests."));
        assert!(text.contains("https://doi.org/10.1234/abc"));
        p.journal = None;
        p.doi = None;
        p.year = None;
        p.authors.clear();
        let text = export_citations(&[p], ExportFormat::Apa);
        assert!(!text.contains("Journal"));
        assert!(!text.contains("doi.org"));
        assert!(!text.contains("()"));
    }

    #[test]
    fn ieee_numbers_entries_and_uses_initials() {
        let p = paper();
        let text = export_citations(&[p.clone(), p], ExportFormat::Ieee);
        assert!(text.contains("[1] A. Rahma, B. Santoso, \"Caffeine and working memory\","));
        assert!(text.contains("Journal of Tests, 2024"));
        assert!(text.contains("doi: 10.1234/abc"));
        assert!(text.contains("[2]"));
    }

    #[test]
    fn bibtex_emits_fields_and_unique_keys() {
        let p = paper();
        let text = export_citations(&[p.clone(), p], ExportFormat::Bibtex);
        assert!(text.contains("@article{rahma2024caffeine,"));
        assert!(text.contains("author = {Ana Rahma and Budi Santoso}"));
        assert!(text.contains("title = {{Caffeine and working memory}}"));
        assert!(text.contains("journal = {Journal of Tests}"));
        assert!(text.contains("year = {2024}"));
        assert!(text.contains("doi = {10.1234/abc}"));
        assert!(text.contains("@article{rahma2024caffeine2,"));
    }

    #[test]
    fn bibtex_omits_missing_fields() {
        let p = Paper {
            title: "Only title".to_string(),
            ..Paper::default()
        };
        let text = export_citations(&[p], ExportFormat::Bibtex);
        assert!(text.contains("@misc{only,"));
        assert!(text.contains("title = {{Only title}}"));
        assert!(!text.contains("author"));
        assert!(!text.contains("year"));
        assert!(!text.contains("journal"));
    }

    #[test]
    fn handles_family_comma_given_and_compact_initials() {
        // OJS/UBSI OAI stores "Family, Given".
        let p = Paper {
            title: "Sistem Informasi".to_string(),
            authors: vec!["Ningsih, Rahayu".to_string(), "Setiawan, Ilham".to_string()],
            journal: Some("Reputasi".to_string()),
            year: Some(2020),
            doi: Some("10.31294/reputasi.v1i1.30".to_string()),
            ..Paper::default()
        };
        let apa = export_citations(&[p.clone()], ExportFormat::Apa);
        assert!(apa.contains("Ningsih, R., & Setiawan, I. (2020)."));
        let ieee = export_citations(&[p], ExportFormat::Ieee);
        assert!(ieee.contains("R. Ningsih, I. Setiawan"));

        // Legacy Europe PMC shape: "Tizhoosh HR".
        let p = Paper {
            title: "Limitations of AI".to_string(),
            authors: vec!["Tizhoosh HR".to_string()],
            year: Some(2026),
            ..Paper::default()
        };
        let apa = export_citations(&[p.clone()], ExportFormat::Apa);
        assert!(apa.contains("Tizhoosh, H. R. (2026)."));
        let ieee = export_citations(&[p], ExportFormat::Ieee);
        assert!(ieee.contains("H. R. Tizhoosh"));
    }
}

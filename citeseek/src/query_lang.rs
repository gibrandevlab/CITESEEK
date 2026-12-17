// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryLang {
    English,
    Indonesian,
    Unknown,
}

const INDONESIAN_WORDS: &[&str] = &[
    "yang", "dan", "di", "ke", "dari", "untuk", "dengan", "pada", "dalam", "apakah",
    "bagaimana", "mengapa", "adalah", "ini", "itu", "tidak", "akan", "atau", "sebagai",
    "oleh", "tentang", "terhadap", "sebuah", "para", "penelitian", "dampak", "efektivitas",
    "meningkatkan", "memori", "kerja", "mahasiswa", "penggunaan", "kemampuan", "berpikir",
    "kritis", "metode", "menekan", "halusinasi", "terbukti", "jangka", "pendek",
];

const ENGLISH_WORDS: &[&str] = &[
    "the", "and", "of", "to", "in", "for", "with", "on", "does", "do", "is", "are", "how",
    "what", "why", "effect", "impact", "improve", "improves", "memory", "working", "students",
    "research", "study", "using", "between", "from", "that", "this", "a", "an", "critical",
    "thinking", "short", "term", "generative", "effectiveness", "reduce", "hallucination",
];

/// Lightweight heuristic without any extra crate. Unknown when no common
/// function words are found (for example a keyword-only query).
pub fn detect_language(text: &str) -> QueryLang {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphabetic())
        .filter(|word| !word.is_empty())
        .collect();
    let id_count = words
        .iter()
        .filter(|word| INDONESIAN_WORDS.contains(word))
        .count();
    let en_count = words
        .iter()
        .filter(|word| ENGLISH_WORDS.contains(word))
        .count();
    if id_count == 0 && en_count == 0 {
        QueryLang::Unknown
    } else if id_count > en_count {
        QueryLang::Indonesian
    } else if en_count > id_count {
        QueryLang::English
    } else {
        QueryLang::Unknown
    }
}

pub fn language_code(language: QueryLang) -> Option<&'static str> {
    match language {
        QueryLang::English => Some("en"),
        QueryLang::Indonesian => Some("id"),
        QueryLang::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_indonesian_and_english_questions() {
        assert_eq!(
            detect_language("Apakah kafein meningkatkan memori kerja jangka pendek?"),
            QueryLang::Indonesian
        );
        assert_eq!(
            detect_language("Does caffeine improve working memory in students?"),
            QueryLang::English
        );
        assert_eq!(detect_language("bge-m3 embeddings"), QueryLang::Unknown);
    }

    #[test]
    fn language_codes_match_filter_values() {
        assert_eq!(language_code(QueryLang::English), Some("en"));
        assert_eq!(language_code(QueryLang::Indonesian), Some("id"));
        assert_eq!(language_code(QueryLang::Unknown), None);
    }
}

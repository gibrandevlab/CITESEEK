// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Some models are only used by later milestones.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    OpenAlex,
    Crossref,
    SemanticScholar,
    Arxiv,
    PubMed,
    EuropePmc,
    Doaj,
    JurnalBsi,
    Upload,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::OpenAlex => "openalex",
            Source::Crossref => "crossref",
            Source::SemanticScholar => "semantic_scholar",
            Source::Arxiv => "arxiv",
            Source::PubMed => "pubmed",
            Source::EuropePmc => "europe_pmc",
            Source::Doaj => "doaj",
            Source::JurnalBsi => "jurnal_bsi",
            Source::Upload => "upload",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "openalex" => Some(Source::OpenAlex),
            "crossref" => Some(Source::Crossref),
            "semantic_scholar" => Some(Source::SemanticScholar),
            "arxiv" => Some(Source::Arxiv),
            "pubmed" => Some(Source::PubMed),
            "europe_pmc" => Some(Source::EuropePmc),
            "doaj" => Some(Source::Doaj),
            "jurnal_bsi" => Some(Source::JurnalBsi),
            "upload" => Some(Source::Upload),
            _ => None,
        }
    }
}

/// Normalized paper metadata shared by search results, cache, and collections.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Paper {
    pub id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub authors: Vec<String>,
    pub journal: Option<String>,
    pub year: Option<i32>,
    pub doi: Option<String>,
    #[serde(rename = "abstract")]
    pub abstract_text: Option<String>,
    pub pdf_url: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub source: Source,
    pub cited_by_count: Option<u32>,
    #[serde(default)]
    pub is_preprint: bool,
    #[serde(default)]
    pub abstract_only: bool,
    pub file_hash: Option<String>,
    #[serde(default)]
    pub pdf_rel_path: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    /// Cosine similarity from the search re-rank; response-only.
    #[serde(default)]
    pub similarity: Option<f32>,
}

impl Paper {
    pub fn pdf_available(&self) -> bool {
        self.pdf_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
    }

    /// First author used in the short author-year citation label.
    pub fn citation_author(&self) -> String {
        let Some(author) = self
            .authors
            .iter()
            .map(|author| author.trim())
            .find(|author| !author.is_empty())
        else {
            return "Anonim".to_string();
        };
        author.chars().take(48).collect()
    }

    pub fn citation_year(&self) -> String {
        self.year
            .map(|year| year.to_string())
            .unwrap_or_else(|| "tanpa tahun".to_string())
    }

    /// `[Penulis, Tahun, hlm. X]` for full-text evidence and
    /// `[Penulis, Tahun, Abstrak]` for abstract/metadata-only entries.
    pub fn citation_label_pages(&self, pages: &[i32], is_abstract: bool) -> String {
        let author = self.citation_author();
        let year = self.citation_year();
        if is_abstract {
            return format!("[{author}, {year}, Abstrak]");
        }
        if pages.is_empty() {
            return format!("[{author}, {year}]");
        }
        let pages = pages
            .iter()
            .map(|page| page.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!("[{author}, {year}, hlm. {pages}]")
    }

    pub fn citation_label(&self, page: Option<i32>, is_abstract: bool) -> String {
        let pages: Vec<i32> = page.into_iter().collect();
        self.citation_label_pages(&pages, is_abstract)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Filters {
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    #[serde(default)]
    pub journal_only: bool,
    #[serde(default)]
    pub pdf_available: bool,
    /// "en", "id", or None for all languages.
    #[serde(default)]
    pub language: Option<String>,
    /// Document category filter ("article", "preprint", "book", "book-chapter",
    /// "proceedings-article", "dissertation", "report", "dataset"), or None for all.
    #[serde(default)]
    pub category: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chunk {
    pub id: i64,
    pub paper_id: String,
    pub page: Option<i32>,
    pub chunk_index: i64,
    pub text: String,
    pub is_abstract: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(JobStatus::Queued),
            "running" => Some(JobStatus::Running),
            "done" => Some(JobStatus::Done),
            "failed" => Some(JobStatus::Failed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    pub message: String,
    pub error: Option<String>,
    pub result_json: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub collection_id: Option<String>,
    pub kind: String,
    pub question: String,
    pub answer: String,
    pub sources_json: String,
    pub filters_json: Option<String>,
    pub llm_model: Option<String>,
    pub embed_model: Option<String>,
    pub paper_ids_json: String,
    pub created_at: String,
    /// User-facing session title; NULL for legacy rows (derive from question).
    #[serde(default)]
    pub session_title: Option<String>,
    /// running | done | partial | failed. Legacy rows default to done.
    #[serde(default)]
    pub status: String,
    /// Full search/chat snapshot JSON for persisted sessions.
    #[serde(default)]
    pub results_json: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::{JobStatus, Source};

    #[test]
    fn source_round_trips_through_db_string() {
        for source in [
            Source::OpenAlex,
            Source::Crossref,
            Source::SemanticScholar,
            Source::Arxiv,
            Source::PubMed,
            Source::EuropePmc,
            Source::Doaj,
            Source::Upload,
        ] {
            assert_eq!(Source::from_db(source.as_str()), Some(source));
        }
        assert_eq!(Source::from_db("unknown"), None);
    }

    #[test]
    fn job_status_round_trips_through_db_string() {
        for status in [
            JobStatus::Queued,
            JobStatus::Running,
            JobStatus::Done,
            JobStatus::Failed,
        ] {
            assert_eq!(JobStatus::from_db(status.as_str()), Some(status));
        }
    }
}

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
#![allow(dead_code)] // Some models are only used by later milestones.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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
            "upload" => Some(Source::Upload),
            _ => None,
        }
    }
}

/// Normalized paper metadata shared by search results, cache, and collections.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
}

impl Paper {
    pub fn pdf_available(&self) -> bool {
        self.pdf_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filters {
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    #[serde(default)]
    pub journal_only: bool,
    #[serde(default)]
    pub pdf_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

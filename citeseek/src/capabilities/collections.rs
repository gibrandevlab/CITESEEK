// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::collections::{self, UploadFields};
use crate::compare::{self, CompareRequest};
use crate::models::{Collection, Paper};
use crate::store;

use super::{CapContext, CapError, Capability, EmptyInput};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CollectionsListOutput {
    pub collections: Vec<Collection>,
}

pub struct CollectionsList;

#[async_trait]
impl Capability for CollectionsList {
    type Input = EmptyInput;
    type Output = CollectionsListOutput;

    const NAME: &'static str = "collections.list";
    const DESCRIPTION: &'static str = "List all paper collections.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let items = collections::list_collections(ctx.db()).await?;
        Ok(CollectionsListOutput { collections: items })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsCreateInput {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CollectionOutput {
    pub collection: Collection,
}

pub struct CollectionsCreate;

#[async_trait]
impl Capability for CollectionsCreate {
    type Input = CollectionsCreateInput;
    type Output = CollectionOutput;

    const NAME: &'static str = "collections.create";
    const DESCRIPTION: &'static str = "Create a new paper collection.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let collection = collections::create_collection(ctx.db(), &input.name).await?;
        Ok(CollectionOutput { collection })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsRenameInput {
    pub id: String,
    pub name: String,
}

pub struct CollectionsRename;

#[async_trait]
impl Capability for CollectionsRename {
    type Input = CollectionsRenameInput;
    type Output = CollectionOutput;

    const NAME: &'static str = "collections.rename";
    const DESCRIPTION: &'static str = "Rename an existing paper collection.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let collection = collections::rename_collection(ctx.db(), &input.id, &input.name).await?;
        Ok(CollectionOutput { collection })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsDeleteInput {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DeletedOutput {
    pub deleted: bool,
}

pub struct CollectionsDelete;

#[async_trait]
impl Capability for CollectionsDelete {
    type Input = CollectionsDeleteInput;
    type Output = DeletedOutput;

    const NAME: &'static str = "collections.delete";
    const DESCRIPTION: &'static str = "Permanently delete a paper collection.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = true;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        collections::delete_collection(ctx.db(), &input.id).await?;
        Ok(DeletedOutput { deleted: true })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsPapersListInput {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PapersOutput {
    pub papers: Vec<Paper>,
}

pub struct CollectionsPapersList;

#[async_trait]
impl Capability for CollectionsPapersList {
    type Input = CollectionsPapersListInput;
    type Output = PapersOutput;

    const NAME: &'static str = "collections.papers.list";
    const DESCRIPTION: &'static str = "List the papers stored in a collection.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let papers = collections::list_collection_papers(ctx.db(), &input.id).await?;
        Ok(PapersOutput { papers })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsPapersSaveInput {
    pub id: String,
    pub paper: Paper,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PaperOutput {
    pub paper: Paper,
}

pub struct CollectionsPapersSave;

#[async_trait]
impl Capability for CollectionsPapersSave {
    type Input = CollectionsPapersSaveInput;
    type Output = PaperOutput;

    const NAME: &'static str = "collections.papers.save";
    const DESCRIPTION: &'static str =
        "Save a paper into a collection, ingesting its PDF or abstract.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let paper =
            collections::save_paper_to_collection(ctx.state(), &input.id, input.paper).await?;
        Ok(PaperOutput { paper })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsPapersRemoveInput {
    pub id: String,
    pub paper_id: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RemovedOutput {
    pub removed: bool,
}

pub struct CollectionsPapersRemove;

#[async_trait]
impl Capability for CollectionsPapersRemove {
    type Input = CollectionsPapersRemoveInput;
    type Output = RemovedOutput;

    const NAME: &'static str = "collections.papers.remove";
    const DESCRIPTION: &'static str = "Remove a paper from a collection.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = true;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        collections::remove_paper(ctx.db(), &input.id, &input.paper_id).await?;
        Ok(RemovedOutput { removed: true })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsPapersUploadInput {
    pub id: String,
    #[serde(default)]
    pub paper: Option<Paper>,
    #[serde(default)]
    pub doi: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub journal: Option<String>,
    #[serde(default)]
    pub file: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct UploadOutput {
    pub paper: Paper,
    pub warnings: Vec<String>,
}

pub struct CollectionsPapersUpload;

#[async_trait]
impl Capability for CollectionsPapersUpload {
    type Input = CollectionsPapersUploadInput;
    type Output = UploadOutput;

    const NAME: &'static str = "collections.papers.upload";
    const DESCRIPTION: &'static str =
        "Upload a user PDF into a collection and ingest its contents.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let fields = UploadFields {
            paper: input.paper,
            doi: input.doi,
            title: input.title,
            authors: input.authors,
            year: input.year,
            journal: input.journal,
        };
        let outcome =
            collections::upload_pdf_to_collection(ctx.state(), &input.id, fields, &input.file)
                .await?;
        Ok(UploadOutput {
            paper: outcome.paper,
            warnings: outcome.warnings,
        })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CollectionsCompareInput {
    pub collection_id: String,
    #[serde(default)]
    pub paper_ids: Vec<String>,
    #[serde(default)]
    pub question: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct JobIdOutput {
    pub job_id: String,
}

pub struct CollectionsCompare;

#[async_trait]
impl Capability for CollectionsCompare {
    type Input = CollectionsCompareInput;
    type Output = JobIdOutput;

    const NAME: &'static str = "collections.compare";
    const DESCRIPTION: &'static str =
        "Start an asynchronous comparison job across 2-8 papers in a collection.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        compare::validate_selection(ctx.db(), &input.collection_id, &input.paper_ids).await?;
        let job_id = store::create_job(ctx.db(), "compare").await?;
        let worker_state = ctx.state().clone();
        let worker_job_id = job_id.clone();
        let collection_id = input.collection_id.clone();
        let request = CompareRequest {
            paper_ids: input.paper_ids,
            question: input.question,
        };
        tokio::spawn(async move {
            compare::run_compare_job(worker_state, worker_job_id, collection_id, request).await;
        });
        Ok(JobIdOutput { job_id })
    }
}

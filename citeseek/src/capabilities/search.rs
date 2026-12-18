// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Serialize;

use crate::search::{SearchRequest, run_search_job};
use crate::store;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SearchStartOutput {
    pub job_id: String,
}

pub struct SearchStart;

#[async_trait]
impl Capability for SearchStart {
    type Input = SearchRequest;
    type Output = SearchStartOutput;

    const NAME: &'static str = "search.start";
    const DESCRIPTION: &'static str =
        "Start an asynchronous academic literature search job and return its job_id.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        if input.question.trim().is_empty() {
            return Err(CapError::bad_request("pertanyaan tidak boleh kosong"));
        }
        let job_id = store::create_job(ctx.db(), "search").await?;
        let worker_state = ctx.state().clone();
        let worker_job_id = job_id.clone();
        tokio::spawn(async move {
            run_search_job(worker_state, worker_job_id, input).await;
        });
        Ok(SearchStartOutput { job_id })
    }
}

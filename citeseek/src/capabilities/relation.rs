// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;

use crate::capabilities::collections::JobIdOutput;
use crate::relation::{self, RelationRequest};
use crate::store;

use super::{CapContext, CapError, Capability};

pub struct RelationStart;

#[async_trait]
impl Capability for RelationStart {
    type Input = RelationRequest;
    type Output = JobIdOutput;

    const NAME: &'static str = "relation.start";
    const DESCRIPTION: &'static str =
        "Start an asynchronous X & Y relation finder job across all 8 sources (direct co-occurrence, no LLM).";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        if input.x.trim().is_empty() || input.y.trim().is_empty() {
            return Err(CapError::bad_request("konsep X dan Y tidak boleh kosong"));
        }
        let job_id = store::create_job(ctx.db(), "relation").await?;
        let worker_state = ctx.state().clone();
        let worker_job_id = job_id.clone();
        tokio::spawn(async move {
            relation::run_relation_job(worker_state, worker_job_id, input).await;
        });
        Ok(JobIdOutput { job_id })
    }
}

// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::models::JobStatus;
use crate::store;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct JobsGetInput {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct JobsGetOutput {
    pub id: String,
    pub kind: String,
    pub status: JobStatus,
    pub message: String,
    pub error: Option<String>,
    pub result: Option<Value>,
    pub created_at: String,
    pub updated_at: String,
}

pub struct JobsGet;

#[async_trait]
impl Capability for JobsGet {
    type Input = JobsGetInput;
    type Output = JobsGetOutput;

    const NAME: &'static str = "jobs.get";
    const DESCRIPTION: &'static str =
        "Get the status, message, and result of a background job by id.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let job = store::get_job(ctx.db(), &input.id)
            .await?
            .ok_or_else(|| CapError::not_found(format!("job {} tidak ditemukan", input.id)))?;
        let result: Option<Value> = job
            .result_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok());
        Ok(JobsGetOutput {
            id: job.id,
            kind: job.kind,
            status: job.status,
            message: job.message,
            error: job.error,
            result,
            created_at: job.created_at,
            updated_at: job.updated_at,
        })
    }
}

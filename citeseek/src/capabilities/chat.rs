// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Serialize;

use crate::chat::{ChatRequest, run_chat_job};
use crate::store;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ChatStartOutput {
    pub job_id: String,
}

pub struct ChatStart;

#[async_trait]
impl Capability for ChatStart {
    type Input = ChatRequest;
    type Output = ChatStartOutput;

    const NAME: &'static str = "chat.start";
    const DESCRIPTION: &'static str =
        "Start an asynchronous retrieval-augmented chat job over a collection.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        if input.message.trim().is_empty() {
            return Err(CapError::bad_request("pesan tidak boleh kosong"));
        }
        if input.collection_id.trim().is_empty() {
            return Err(CapError::bad_request("koleksi harus dipilih"));
        }
        let job_id = store::create_job(ctx.db(), "chat").await?;
        let worker_state = ctx.state().clone();
        let worker_job_id = job_id.clone();
        tokio::spawn(async move {
            run_chat_job(worker_state, worker_job_id, input).await;
        });
        Ok(ChatStartOutput { job_id })
    }
}

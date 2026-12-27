// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::sessions::{self, SessionDetail, SessionSummary};
use crate::store;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SessionsListInput {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub collection_id: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SessionsListOutput {
    pub sessions: Vec<SessionSummary>,
}

pub struct SessionsList;

#[async_trait]
impl Capability for SessionsList {
    type Input = SessionsListInput;
    type Output = SessionsListOutput;

    const NAME: &'static str = "sessions.list";
    const DESCRIPTION: &'static str =
        "List search and chat sessions with optional kind/collection filters and pagination.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let kind = input
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|kind| !kind.is_empty());
        let collection_id = input
            .collection_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let limit = input.limit.unwrap_or(100).clamp(1, 200);
        let offset = input.offset.unwrap_or(0).max(0);
        let sessions =
            sessions::list_sessions(ctx.db(), kind, collection_id, limit, offset).await?;
        Ok(SessionsListOutput { sessions })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SessionsGetInput {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SessionOutput {
    pub session: SessionDetail,
}

pub struct SessionsGet;

#[async_trait]
impl Capability for SessionsGet {
    type Input = SessionsGetInput;
    type Output = SessionOutput;

    const NAME: &'static str = "sessions.get";
    const DESCRIPTION: &'static str = "Get a single search or chat session with its results snapshot.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let session = sessions::get_session(ctx.db(), &input.id)
            .await?
            .ok_or_else(|| CapError::not_found(format!("sesi {} tidak ditemukan", input.id)))?;
        // Backfill legacy search snapshots: results were only stored inside
        // the session JSON, so citation export could not find them in `papers`.
        if session.kind == "search"
            && let Some(results) = &session.results
            && let Ok(snapshot) = serde_json::from_value::<sessions::SearchSnapshot>(results.clone())
        {
            let papers: Vec<_> = snapshot.results.into_iter().map(|item| item.paper).collect();
            if let Err(err) = store::upsert_papers(ctx.db(), &papers).await {
                tracing::warn!(session_id = input.id, error = %err, "gagal menyimpan ulang paper dari snapshot sesi");
            }
        }
        Ok(SessionOutput { session })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SessionsDeleteInput {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SessionsDeletedOutput {
    pub deleted: bool,
}

pub struct SessionsDelete;

#[async_trait]
impl Capability for SessionsDelete {
    type Input = SessionsDeleteInput;
    type Output = SessionsDeletedOutput;

    const NAME: &'static str = "sessions.delete";
    const DESCRIPTION: &'static str = "Permanently delete a stored search or chat session.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = true;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        if !sessions::delete_session(ctx.db(), &input.id).await? {
            return Err(CapError::not_found(format!(
                "sesi {} tidak ditemukan",
                input.id
            )));
        }
        Ok(SessionsDeletedOutput { deleted: true })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SessionsRenameInput {
    pub id: String,
    pub title: String,
}

pub struct SessionsRename;

#[async_trait]
impl Capability for SessionsRename {
    type Input = SessionsRenameInput;
    type Output = SessionOutput;

    const NAME: &'static str = "sessions.rename";
    const DESCRIPTION: &'static str = "Rename a stored search or chat session.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(CapError::bad_request("judul sesi tidak boleh kosong"));
        }
        if title.chars().count() > 200 {
            return Err(CapError::bad_request("judul sesi maksimal 200 karakter"));
        }
        let session = sessions::rename_session(ctx.db(), &input.id, title)
            .await?
            .ok_or_else(|| CapError::not_found(format!("sesi {} tidak ditemukan", input.id)))?;
        Ok(SessionOutput { session })
    }
}

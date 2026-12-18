// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::workspace;

use super::{CapContext, CapError, Capability, EmptyInput};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct WorkspaceSettingsOutput {
    pub workspace_root: String,
}

pub struct SettingsWorkspaceGet;

#[async_trait]
impl Capability for SettingsWorkspaceGet {
    type Input = EmptyInput;
    type Output = WorkspaceSettingsOutput;

    const NAME: &'static str = "settings.workspace.get";
    const DESCRIPTION: &'static str = "Get the configured workspace root directory.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        let root = workspace::current_root(
            ctx.db(),
            std::path::Path::new(&ctx.config().workspace_root),
        )
        .await?;
        Ok(WorkspaceSettingsOutput {
            workspace_root: root.to_string_lossy().to_string(),
        })
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SettingsWorkspaceUpdateInput {
    pub workspace_root: String,
}

pub struct SettingsWorkspaceUpdate;

#[async_trait]
impl Capability for SettingsWorkspaceUpdate {
    type Input = SettingsWorkspaceUpdateInput;
    type Output = WorkspaceSettingsOutput;

    const NAME: &'static str = "settings.workspace.update";
    const DESCRIPTION: &'static str = "Set the workspace root directory used for stored PDFs.";
    const READ_ONLY: bool = false;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let root = workspace::save_root(ctx.db(), &input.workspace_root).await?;
        Ok(WorkspaceSettingsOutput {
            workspace_root: root.to_string_lossy().to_string(),
        })
    }
}

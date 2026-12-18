// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Serialize;

use super::{CapContext, CapError, Capability, EmptyInput};

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SystemHealthOutput {
    pub status: String,
    pub version: String,
}

pub struct SystemHealth;

#[async_trait]
impl Capability for SystemHealth {
    type Input = EmptyInput;
    type Output = SystemHealthOutput;

    const NAME: &'static str = "system.health";
    const DESCRIPTION: &'static str = "Report the backend health status.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(_ctx: &CapContext, _input: Self::Input) -> Result<Self::Output, CapError> {
        Ok(SystemHealthOutput {
            status: "ok".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        })
    }
}

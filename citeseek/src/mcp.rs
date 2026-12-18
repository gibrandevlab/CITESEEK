// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Model Context Protocol (MCP) server derived directly from the capability
//! registry.
//!
//! Tool names, descriptions, input/output JSON Schemas, and the read-only /
//! destructive hints all come straight from [`crate::capabilities::all`]. There
//! is no hand-written tool list: adding a capability to the registry (with
//! `expose_mcp = true`) automatically exposes it here.
//!
//! The server speaks MCP over stdio (see [`serve_stdio`]). Stdout is reserved
//! exclusively for the protocol; every diagnostic must go to stderr.

use std::sync::Arc;

use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use serde_json::Value;

use crate::AppState;
use crate::capabilities::{self, CapContext, CapabilityDescriptor};

/// MCP server exposing every capability that opted in with `expose_mcp = true`.
#[derive(Clone)]
pub struct CapabilityServer {
    ctx: CapContext,
}

impl CapabilityServer {
    pub fn new(state: AppState) -> Self {
        Self {
            ctx: CapContext::from(state),
        }
    }

    /// Capabilities that should be visible as MCP tools.
    pub fn exposed() -> Vec<CapabilityDescriptor> {
        capabilities::all()
            .into_iter()
            .filter(|cap| cap.expose_mcp == Some(true))
            .collect()
    }

    fn descriptor(name: &str) -> Option<CapabilityDescriptor> {
        Self::exposed().into_iter().find(|cap| cap.name == name)
    }

    fn tool_from(cap: &CapabilityDescriptor) -> Tool {
        let annotations = ToolAnnotations::new()
            .read_only(cap.read_only)
            .destructive(cap.destructive);
        Tool::new(cap.name, cap.description, schema_object(&cap.input_schema))
            .with_raw_output_schema(schema_object(&cap.output_schema))
            .with_annotations(annotations)
    }
}

fn schema_object(schema: &Value) -> Arc<JsonObject> {
    Arc::new(schema.as_object().cloned().unwrap_or_default())
}

impl ServerHandler for CapabilityServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("citeseek", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "CiteSeek capabilities. Tool names, descriptions, and schemas are derived from \
                 the capability registry; destructive tools are annotated as such.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let tools = Self::exposed().iter().map(Self::tool_from).collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.as_ref();
        if Self::descriptor(name).is_none() {
            return Err(McpError::invalid_params(
                format!("tool tidak ditemukan: {name}"),
                None,
            ));
        }
        let input = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        match capabilities::invoke(&self.ctx, name, input).await {
            Ok(value) => Ok(CallToolResult::structured(value).into()),
            // Surface execution failures as tool-level errors so the caller can
            // read the message, per the MCP `call_tool` contract.
            Err(err) => Ok(CallToolResult::error(vec![ContentBlock::text(err.to_string())]).into()),
        }
    }
}

/// Serve the capability registry over MCP on stdin/stdout until the client
/// disconnects. Nothing is written to stdout except MCP protocol messages.
pub async fn serve_stdio(state: AppState) -> anyhow::Result<()> {
    let server = CapabilityServer::new(state);
    let transport = rmcp::transport::io::stdio();
    let running = rmcp::serve_server(server, transport)
        .await
        .map_err(|err| anyhow::anyhow!("gagal memulai MCP stdio: {err}"))?;
    running
        .waiting()
        .await
        .map_err(|err| anyhow::anyhow!("MCP stdio berhenti: {err}"))?;
    Ok(())
}

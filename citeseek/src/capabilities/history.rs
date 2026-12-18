// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::history;
use crate::sessions;

use super::{CapContext, CapError, Capability};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct HistoryListInput {
    #[serde(default)]
    pub collection_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct HistoryListOutput {
    pub entries: Vec<Value>,
}

pub struct HistoryList;

#[async_trait]
impl Capability for HistoryList {
    type Input = HistoryListInput;
    type Output = HistoryListOutput;

    const NAME: &'static str = "history.list";
    const DESCRIPTION: &'static str = "List past search and chat history entries newest first.";
    const READ_ONLY: bool = true;
    const DESTRUCTIVE: bool = false;
    const EXPOSE_MCP: Option<bool> = Some(true);
    const INTERNAL: Option<bool> = Some(false);

    async fn run(ctx: &CapContext, input: Self::Input) -> Result<Self::Output, CapError> {
        let collection_id = input
            .collection_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let kind = input
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|kind| !kind.is_empty());
        let entries = history::list_history(ctx.db(), collection_id, kind).await?;
        let items: Vec<Value> = entries
            .into_iter()
            .map(|entry| {
                let title = sessions::display_title(&entry);
                let sources: Value = serde_json::from_str(&entry.sources_json)
                    .unwrap_or_else(|_| Value::Array(Vec::new()));
                let paper_ids: Value = serde_json::from_str(&entry.paper_ids_json)
                    .unwrap_or_else(|_| Value::Array(Vec::new()));
                let filters: Option<Value> = entry
                    .filters_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok());
                json!({
                    "id": entry.id,
                    "collection_id": entry.collection_id,
                    "kind": entry.kind,
                    "kind_label": history::kind_label(&entry.kind),
                    "title": title,
                    "session_title": entry.session_title,
                    "status": entry.status,
                    "has_results": entry.results_json.is_some(),
                    "question": entry.question,
                    "answer": entry.answer,
                    "sources": sources,
                    "paper_ids": paper_ids,
                    "filters": filters,
                    "llm_model": entry.llm_model,
                    "embed_model": entry.embed_model,
                    "created_at": entry.created_at,
                })
            })
            .collect();
        Ok(HistoryListOutput { entries: items })
    }
}

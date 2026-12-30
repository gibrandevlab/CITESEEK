// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Persist a multi-PDF X & Y relation chain into a CiteSeek collection
//! together with its graph metadata (`relation_bundles`) so `/chat` understands
//! the role of each paper along `X -> B -> Y`.

use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

use crate::AppState;
use crate::collections;
use crate::errors::AppError;
use crate::relation::bridge::BridgeEdge;
use crate::store;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RelationBundle {
    pub id: String,
    pub collection_id: String,
    pub concept_x: String,
    pub concept_y: String,
    pub hop_count: u8,
    pub status: String,
    pub edges: Vec<BridgeEdge>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SaveBundleRequest {
    pub concept_x: String,
    pub concept_y: String,
    #[serde(default)]
    pub hop_count: u8,
    pub status: String,
    pub edges: Vec<BridgeEdge>,
    /// Optional custom name when creating a new collection.
    #[serde(default)]
    pub collection_name: Option<String>,
    /// Optional existing collection id; if omitted a new collection is created.
    #[serde(default)]
    pub collection_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SaveBundleResponse {
    pub collection_id: String,
    pub collection_name: String,
    pub saved_papers: usize,
    pub bundle: RelationBundle,
    pub chat_url: String,
}

fn default_bundle_name(req: &SaveBundleRequest) -> String {
    let mut chain: Vec<&str> = Vec::new();
    if let Some(first) = req.edges.first() {
        chain.push(first.from.trim());
        for edge in &req.edges {
            chain.push(edge.to.trim());
        }
    } else {
        chain.push(req.concept_x.trim());
        chain.push(req.concept_y.trim());
    }
    let raw = format!("Hubungan: {}", chain.join(" -> "));
    raw.chars().take(120).collect()
}

pub async fn get_bundle_for_collection(
    pool: &SqlitePool,
    collection_id: &str,
) -> Result<Option<RelationBundle>, AppError> {
    let row = sqlx::query(
        "SELECT id, collection_id, concept_x, concept_y, hop_count, status, edges_json, created_at \
         FROM relation_bundles WHERE collection_id = ?",
    )
    .bind(collection_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };
    let edges_json: String = row.try_get("edges_json")?;
    let edges: Vec<BridgeEdge> = serde_json::from_str(&edges_json).unwrap_or_default();
    let hop_i64: i64 = row.try_get("hop_count")?;
    Ok(Some(RelationBundle {
        id: row.try_get("id")?,
        collection_id: row.try_get("collection_id")?,
        concept_x: row.try_get("concept_x")?,
        concept_y: row.try_get("concept_y")?,
        hop_count: hop_i64.clamp(0, u8::MAX as i64) as u8,
        status: row.try_get("status")?,
        edges,
        created_at: row.try_get("created_at")?,
    }))
}

pub async fn save_bundle(
    state: &AppState,
    req: SaveBundleRequest,
) -> Result<SaveBundleResponse, AppError> {
    if req.concept_x.trim().is_empty() || req.concept_y.trim().is_empty() {
        return Err(AppError::BadRequest(
            "concept_x dan concept_y tidak boleh kosong".to_string(),
        ));
    }
    if req.edges.is_empty() {
        return Err(AppError::BadRequest(
            "rantai hubungan tidak memiliki edge/paper untuk disimpan".to_string(),
        ));
    }

    let collection = if let Some(cid) = req
        .collection_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        collections::get_collection(&state.db, cid)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("koleksi {cid} tidak ditemukan")))?
    } else {
        let base_name = req
            .collection_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| default_bundle_name(&req));
        // If a collection with the exact same name already exists, append a short suffix.
        match collections::create_collection(&state.db, &base_name).await {
            Ok(col) => col,
            Err(_) => {
                let unique = format!(
                    "{} ({})",
                    base_name.chars().take(108).collect::<String>(),
                    &Uuid::new_v4().to_string()[..6]
                );
                collections::create_collection(&state.db, &unique).await?
            }
        }
    };

    // Save every unique paper referenced by the chain edges into the collection.
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut saved_papers = 0usize;
    for edge in &req.edges {
        let Some(paper_id) = edge.paper.id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !seen_ids.insert(paper_id.to_string()) {
            continue;
        }
        if let Some(paper) = store::get_paper(&state.db, paper_id).await? {
            if let Err(err) =
                collections::save_paper_to_collection(state, &collection.id, paper).await
            {
                tracing::warn!(
                    collection_id = %collection.id,
                    paper_id,
                    error = %err,
                    "gagal menyimpan paper rantai ke koleksi; lanjut dengan tautan metadata"
                );
                let _ = collections::add_paper(&state.db, &collection.id, paper_id).await;
            }
            saved_papers += 1;
        }
    }

    let id = Uuid::new_v4().to_string();
    let edges_json = serde_json::to_string(&req.edges)
        .map_err(|e| AppError::Internal(format!("gagal serialisasi edges rantai: {e}")))?;

    sqlx::query(
        "INSERT INTO relation_bundles (id, collection_id, concept_x, concept_y, hop_count, status, edges_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(collection_id) DO UPDATE SET \
           concept_x = excluded.concept_x, \
           concept_y = excluded.concept_y, \
           hop_count = excluded.hop_count, \
           status = excluded.status, \
           edges_json = excluded.edges_json",
    )
    .bind(&id)
    .bind(&collection.id)
    .bind(req.concept_x.trim())
    .bind(req.concept_y.trim())
    .bind(req.hop_count as i64)
    .bind(req.status.trim())
    .bind(&edges_json)
    .execute(&state.db)
    .await?;

    let bundle = get_bundle_for_collection(&state.db, &collection.id)
        .await?
        .ok_or_else(|| AppError::Internal("bundle gagal dibaca kembali setelah simpan".to_string()))?;

    let chat_url = format!("/chat?collection={}", collection.id);
    Ok(SaveBundleResponse {
        collection_id: collection.id,
        collection_name: collection.name,
        saved_papers,
        bundle,
        chat_url,
    })
}

/// Build a concise graph-role summary to prepend when chatting inside a
/// collection created from a Relation Finder bundle.
pub fn format_bundle_context(bundle: &RelationBundle) -> String {
    let mut lines = Vec::new();
    let kind = if bundle.hop_count == 0 {
        "bukti langsung"
    } else {
        "hipotesis jembatan tidak langsung"
    };
    lines.push(format!(
        "[Konteks rantai hubungan ({kind}, {} hop): {} <-> {}]",
        bundle.hop_count, bundle.concept_x, bundle.concept_y
    ));
    for (idx, edge) in bundle.edges.iter().enumerate() {
        lines.push(format!(
            "- Sambungan {}: {} -> {} (paper: \"{}\")",
            idx + 1,
            edge.from,
            edge.to,
            edge.paper.title
        ));
    }
    lines.join("\n")
}

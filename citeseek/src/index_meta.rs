// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Which embedding identity owns the stored index.
//!
//! The identity stored in `app_settings` is
//! `{provider, model_id, quantization, revision, dim}`. A change to *any* of
//! those fields marks the index as needing a rebuild instead of silently
//! mixing vectors produced by different backends, model revisions, or
//! dimensions under the same `embeddings.model` key.
//!
//! Nothing is deleted automatically: the flag tells the caller a rebuild is
//! required. When the new provider uses the same `model_id` as the indexed
//! one, [`observe_embeddings`] refuses to continue (returns an error) so the
//! new vectors cannot be stored under the old key.
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::errors::AppError;

const KEY_PROVIDER: &str = "embedding_index_provider";
const KEY_MODEL_ID: &str = "embedding_index_model_id";
const KEY_QUANTIZATION: &str = "embedding_index_quantization";
const KEY_REVISION: &str = "embedding_index_revision";
const KEY_DIM: &str = "embedding_index_dim";
const KEY_NEEDS_REBUILD: &str = "embedding_index_needs_rebuild";
const KEY_REASON: &str = "embedding_index_rebuild_reason";

/// Everything that must stay identical for an index to be reused. `dim` is
/// filled from the vectors by [`observe_embeddings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexIdentity {
    pub provider: String,
    pub model_id: String,
    pub quantization: Option<String>,
    pub revision: Option<String>,
    pub dim: usize,
}

#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct IndexStatus {
    pub provider: Option<String>,
    pub model_id: Option<String>,
    pub quantization: Option<String>,
    pub revision: Option<String>,
    pub dim: Option<usize>,
    pub needs_rebuild: bool,
    pub reason: Option<String>,
}

impl IndexStatus {
    pub fn identity(&self) -> Option<IndexIdentity> {
        Some(IndexIdentity {
            provider: self.provider.clone()?,
            model_id: self.model_id.clone()?,
            quantization: self.quantization.clone(),
            revision: self.revision.clone(),
            dim: self.dim?,
        })
    }
}

async fn get_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>, AppError> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(value)
}

async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO app_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

async fn delete_setting(pool: &SqlitePool, key: &str) -> Result<(), AppError> {
    sqlx::query("DELETE FROM app_settings WHERE key = ?")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

async fn set_identity(pool: &SqlitePool, identity: &IndexIdentity) -> Result<(), AppError> {
    set_setting(pool, KEY_PROVIDER, &identity.provider).await?;
    set_setting(pool, KEY_MODEL_ID, &identity.model_id).await?;
    set_setting(pool, KEY_DIM, &identity.dim.to_string()).await?;
    set_optional(pool, KEY_QUANTIZATION, identity.quantization.as_deref()).await?;
    set_optional(pool, KEY_REVISION, identity.revision.as_deref()).await?;
    Ok(())
}

async fn set_optional(pool: &SqlitePool, key: &str, value: Option<&str>) -> Result<(), AppError> {
    match value {
        Some(value) => set_setting(pool, key, value).await,
        None => delete_setting(pool, key).await,
    }
}

pub async fn load(pool: &SqlitePool) -> Result<IndexStatus, AppError> {
    let provider = get_setting(pool, KEY_PROVIDER).await?;
    let model_id = get_setting(pool, KEY_MODEL_ID).await?;
    let quantization = get_setting(pool, KEY_QUANTIZATION).await?;
    let revision = get_setting(pool, KEY_REVISION).await?;
    let dim = get_setting(pool, KEY_DIM)
        .await?
        .and_then(|value| value.trim().parse::<usize>().ok());
    let needs_rebuild = get_setting(pool, KEY_NEEDS_REBUILD)
        .await?
        .is_some_and(|value| value.trim() == "1");
    let reason = get_setting(pool, KEY_REASON).await?;
    Ok(IndexStatus {
        provider,
        model_id,
        quantization,
        revision,
        dim,
        needs_rebuild,
        reason,
    })
}

async fn mark_needs_rebuild(pool: &SqlitePool, reason: &str) -> Result<(), AppError> {
    set_setting(pool, KEY_NEEDS_REBUILD, "1").await?;
    set_setting(pool, KEY_REASON, reason).await?;
    Ok(())
}

async fn clear_rebuild(pool: &SqlitePool) -> Result<(), AppError> {
    set_setting(pool, KEY_NEEDS_REBUILD, "0").await?;
    delete_setting(pool, KEY_REASON).await?;
    Ok(())
}

/// Adopt the model/dimension of vectors written before bookkeeping existed.
/// Returns the legacy row when present.
async fn legacy_row(pool: &SqlitePool) -> Result<Option<(String, usize)>, AppError> {
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT model, length(vector) / 4 AS dimension FROM embeddings \
         ORDER BY created_at DESC, chunk_id DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(model, dimension)| (model, dimension.max(0) as usize)))
}

fn describe_difference(indexed: &IndexIdentity, active: &IndexIdentity) -> String {
    let mut fields = Vec::new();
    if indexed.provider != active.provider {
        fields.push(format!(
            "provider index {} -> provider aktif {}",
            indexed.provider, active.provider
        ));
    }
    if indexed.model_id != active.model_id {
        fields.push(format!(
            "model_id index {} -> model_id aktif {}",
            indexed.model_id, active.model_id
        ));
    }
    if indexed.quantization != active.quantization {
        fields.push(format!(
            "quantization index {:?} -> quantization aktif {:?}",
            indexed.quantization, active.quantization
        ));
    }
    if indexed.revision != active.revision {
        fields.push(format!(
            "revision index {:?} -> revision aktif {:?}",
            indexed.revision, active.revision
        ));
    }
    if indexed.dim != active.dim {
        fields.push(format!(
            "dimensi index {} -> dimensi aktif {}",
            indexed.dim, active.dim
        ));
    }
    format!(
        "identitas embedding index berubah ({}); index perlu rebuild",
        fields.join("; ")
    )
}

/// Record the identity that produced these vectors.
///
/// - Fresh index: the first batch fixes the identity.
/// - Legacy index without bookkeeping: adopted; when model and dimension match
///   the active identity, the missing provider/quantization/revision are filled
///   in without forcing a rebuild.
/// - Same `model_id` but another identity field changed: the index is marked
///   `needs_rebuild` and this call fails, because storing the new vectors under
///   the same `embeddings.model` key would mix incompatible vectors.
/// - Different `model_id`: the index is marked `needs_rebuild`; the newer
///   vectors live under their own `model` key, so they are reported but not
///   mixed with the old ones.
pub async fn observe_embeddings(
    pool: &SqlitePool,
    identity: &IndexIdentity,
    vectors: &[Vec<f32>],
) -> Result<IndexStatus, AppError> {
    let Some(first) = vectors.first() else {
        return load(pool).await;
    };
    let dim = first.len();
    if dim == 0 {
        return Err(AppError::InvalidResponse(
            "provider embedding mengembalikan vektor kosong".to_string(),
        ));
    }
    if let Some(mismatched) = vectors.iter().find(|vector| vector.len() != dim) {
        return Err(AppError::InvalidResponse(format!(
            "provider embedding mengembalikan dimensi tidak konsisten ({} dan {})",
            dim,
            mismatched.len()
        )));
    }
    let mut active = identity.clone();
    active.dim = dim;

    let mut status = load(pool).await?;
    if status.identity().is_none() {
        match legacy_row(pool).await? {
            None => {
                set_identity(pool, &active).await?;
                clear_rebuild(pool).await?;
                return load(pool).await;
            }
            Some((model, legacy_dim))
                if model == active.model_id && legacy_dim == active.dim =>
            {
                // Same vectors by model/dimension: only fill the metadata that
                // did not exist before. This is a migration, not a change.
                set_identity(pool, &active).await?;
                clear_rebuild(pool).await?;
                return load(pool).await;
            }
            Some((model, legacy_dim)) => {
                let legacy = IndexIdentity {
                    provider: "legacy".to_string(),
                    model_id: model,
                    quantization: None,
                    revision: None,
                    dim: legacy_dim,
                };
                set_identity(pool, &legacy).await?;
                clear_rebuild(pool).await?;
            }
        }
        status = load(pool).await?;
    }

    let indexed = status
        .identity()
        .expect("identitas index harus terisi setelah bootstrap");
    if indexed == active {
        if status.needs_rebuild {
            clear_rebuild(pool).await?;
            status.needs_rebuild = false;
            status.reason = None;
        }
        return Ok(status);
    }

    let reason = describe_difference(&indexed, &active);
    mark_needs_rebuild(pool, &reason).await?;
    if indexed.model_id == active.model_id {
        // The vectors would share the same `embeddings.model` key as the old
        // index. Fail loudly rather than silently mixing them.
        return Err(AppError::InvalidResponse(reason));
    }
    status.needs_rebuild = true;
    status.reason = Some(reason);
    Ok(status)
}

/// Drop the stored identity so the next [`observe_embeddings`] starts fresh.
/// Call this only after all old vectors have been removed/rebuilt.
#[allow(dead_code)]
pub async fn reset(pool: &SqlitePool) -> Result<(), AppError> {
    for key in [
        KEY_PROVIDER,
        KEY_MODEL_ID,
        KEY_QUANTIZATION,
        KEY_REVISION,
        KEY_DIM,
    ] {
        delete_setting(pool, key).await?;
    }
    clear_rebuild(pool).await
}

/// Check whether switching the active embedding provider/model creates a
/// mismatch with the currently indexed vectors, and mark `needs_rebuild`
/// accordingly without deleting any vectors automatically.
pub async fn check_provider_switch(
    pool: &SqlitePool,
    target: &IndexIdentity,
) -> Result<IndexStatus, AppError> {
    let status = load(pool).await?;
    if let Some(indexed) = status.identity() {
        let same_backend = indexed.provider == target.provider
            && indexed.model_id == target.model_id
            && indexed.quantization == target.quantization
            && indexed.revision == target.revision;
        if same_backend {
            if status.needs_rebuild {
                clear_rebuild(pool).await?;
            }
        } else {
            let mut compare_target = target.clone();
            compare_target.dim = indexed.dim;
            let reason = describe_difference(&indexed, &compare_target);
            mark_needs_rebuild(pool, &reason).await?;
        }
    } else if let Some((legacy_model, _)) = legacy_row(pool).await? {
        if target.provider == "native" || legacy_model != target.model_id {
            let reason = format!(
                "index lama (model {legacy_model}) berbeda dengan provider aktif {}; index perlu rebuild",
                target.provider
            );
            mark_needs_rebuild(pool, &reason).await?;
        } else if status.needs_rebuild {
            clear_rebuild(pool).await?;
        }
    }
    load(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding_provider::ProviderKind;

    fn identity(provider: ProviderKind, model: &str, dimension: usize) -> IndexIdentity {
        let (quantization, revision) = match provider {
            ProviderKind::Native => (
                Some("int8".to_string()),
                Some("4de13258303883538bd53b696b452bf8099f0858".to_string()),
            ),
            _ => (None, None),
        };
        IndexIdentity {
            provider: provider.as_str().to_string(),
            model_id: model.to_string(),
            quantization,
            revision,
            dim: dimension,
        }
    }

    async fn insert_legacy_vector(pool: &SqlitePool, model: &str, dimensions: usize) {
        sqlx::query(
            "INSERT INTO papers (id, title, authors, source) VALUES ('p', 'T', '[]', 'openalex')",
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO chunks (id, paper_id, chunk_index, text) VALUES (1, 'p', 0, 'x')",
        )
        .execute(pool)
        .await
        .unwrap();
        let vector = crate::vector::encode_vector(&vec![0.1f32; dimensions]);
        sqlx::query(
            "INSERT INTO embeddings (file_hash, model, chunk_id, vector) VALUES ('h', ?, 1, ?)",
        )
        .bind(model)
        .bind(vector)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn first_batch_sets_all_identity_fields() {
        let pool = crate::db::test_pool().await.unwrap();
        let status = observe_embeddings(
            &pool,
            &identity(ProviderKind::Native, "bge-m3", 0),
            &[vec![0.1, 0.2, 0.3]],
        )
        .await
        .unwrap();
        assert_eq!(status.provider.as_deref(), Some("native"));
        assert_eq!(status.model_id.as_deref(), Some("bge-m3"));
        assert_eq!(status.quantization.as_deref(), Some("int8"));
        assert_eq!(
            status.revision.as_deref(),
            Some("4de13258303883538bd53b696b452bf8099f0858")
        );
        assert_eq!(status.dim, Some(3));
        assert!(!status.needs_rebuild);
        pool.close().await;
    }

    #[tokio::test]
    async fn any_identity_field_change_marks_index_for_rebuild() {
        let pool = crate::db::test_pool().await.unwrap();
        observe_embeddings(
            &pool,
            &identity(ProviderKind::Native, "bge-m3", 0),
            &[vec![0.1, 0.2]],
        )
        .await
        .unwrap();

        // Different model_id: reported (new vectors have their own key).
        let other_model = observe_embeddings(
            &pool,
            &identity(ProviderKind::Api, "other-model", 0),
            &[vec![0.3, 0.4]],
        )
        .await
        .unwrap();
        assert!(other_model.needs_rebuild);
        assert!(other_model.reason.unwrap().contains("model_id"));

        // Switching back to the indexed identity clears the flag.
        let back = observe_embeddings(
            &pool,
            &identity(ProviderKind::Native, "bge-m3", 0),
            &[vec![0.1, 0.2]],
        )
        .await
        .unwrap();
        assert!(!back.needs_rebuild);
        pool.close().await;
    }

    #[tokio::test]
    async fn provider_change_with_same_model_is_refused_instead_of_mixed() {
        let pool = crate::db::test_pool().await.unwrap();
        observe_embeddings(
            &pool,
            &identity(ProviderKind::Ollama, "bge-m3", 0),
            &[vec![0.1, 0.2]],
        )
        .await
        .unwrap();
        let error = observe_embeddings(
            &pool,
            &identity(ProviderKind::Native, "bge-m3", 0),
            &[vec![0.3, 0.4]],
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("perlu rebuild"));
        let status = load(&pool).await.unwrap();
        assert!(status.needs_rebuild);
        // The indexed identity is kept: the old vectors still define it.
        assert_eq!(status.provider.as_deref(), Some("ollama"));
        pool.close().await;
    }

    #[tokio::test]
    async fn same_model_with_new_dimension_is_rejected_instead_of_mixed() {
        let pool = crate::db::test_pool().await.unwrap();
        observe_embeddings(
            &pool,
            &identity(ProviderKind::Ollama, "bge-m3", 0),
            &[vec![0.1, 0.2]],
        )
        .await
        .unwrap();
        let error = observe_embeddings(
            &pool,
            &identity(ProviderKind::Ollama, "bge-m3", 0),
            &[vec![0.1, 0.2, 0.3]],
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("dimensi"));
        assert!(load(&pool).await.unwrap().needs_rebuild);
        pool.close().await;
    }

    #[tokio::test]
    async fn legacy_vectors_matching_model_and_dimension_are_adopted() {
        let pool = crate::db::test_pool().await.unwrap();
        insert_legacy_vector(&pool, "legacy", 4).await;

        let same = observe_embeddings(
            &pool,
            &identity(ProviderKind::Api, "legacy", 0),
            &[vec![1.0, 0.0, 0.0, 0.0]],
        )
        .await
        .unwrap();
        assert!(!same.needs_rebuild);
        assert_eq!(same.provider.as_deref(), Some("api"));
        assert_eq!(same.model_id.as_deref(), Some("legacy"));
        assert_eq!(same.dim, Some(4));
        pool.close().await;
    }

    #[tokio::test]
    async fn legacy_vectors_with_another_model_trigger_rebuild() {
        let pool = crate::db::test_pool().await.unwrap();
        insert_legacy_vector(&pool, "legacy", 4).await;
        let other = observe_embeddings(
            &pool,
            &identity(ProviderKind::Api, "bge-m3", 0),
            &[vec![1.0, 0.0, 0.0, 0.0]],
        )
        .await
        .unwrap();
        assert!(other.needs_rebuild);
        assert_eq!(other.model_id.as_deref(), Some("legacy"));
        pool.close().await;
    }

    #[tokio::test]
    async fn reset_drops_identity_so_next_batch_starts_fresh() {
        let pool = crate::db::test_pool().await.unwrap();
        observe_embeddings(
            &pool,
            &identity(ProviderKind::Api, "m1", 0),
            &[vec![0.1, 0.2]],
        )
        .await
        .unwrap();
        reset(&pool).await.unwrap();
        assert!(load(&pool).await.unwrap().model_id.is_none());
        let fresh = observe_embeddings(
            &pool,
            &identity(ProviderKind::Api, "m2", 0),
            &[vec![0.1, 0.2]],
        )
        .await
        .unwrap();
        assert!(!fresh.needs_rebuild);
        assert_eq!(fresh.model_id.as_deref(), Some("m2"));
        pool.close().await;
    }
}

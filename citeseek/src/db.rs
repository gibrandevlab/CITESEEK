// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha384};
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

use crate::errors::AppError;

/// Migrations embedded at compile time. `sqlx` checksums the exact SQL bytes,
/// so a file checked out with different line endings (CRLF vs LF) looks like
/// an edited migration and aborts startup.
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

const BACKUP_DIR_NAME: &str = "backups";
const BACKUP_KEEP: usize = 5;

/// Rewrite stored migration checksums that differ from the embedded ones only
/// by line endings. This keeps databases created by builds whose migration
/// files were CRLF (or LF) usable after the repository pins `eol=lf`.
///
/// Any mismatch that is not a pure line-ending difference is left untouched
/// so `sqlx` still reports genuinely modified migrations.
async fn repair_line_ending_checksums(pool: &SqlitePool) -> Result<(), AppError> {
    let table_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations')",
    )
    .fetch_one(pool)
    .await?;
    if !table_exists {
        return Ok(());
    }

    let applied: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations")
            .fetch_all(pool)
            .await?;

    for migration in MIGRATOR.iter() {
        let Some((_, stored)) = applied
            .iter()
            .find(|(version, _)| *version == migration.version)
        else {
            continue;
        };
        if stored.as_slice() == migration.checksum.as_ref() {
            continue;
        }

        let sql = migration.sql.as_str();
        let lf = sql.replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        let is_line_ending_only = [lf.as_bytes(), crlf.as_bytes()]
            .iter()
            .any(|candidate| Sha384::digest(candidate).as_slice() == stored.as_slice());
        if is_line_ending_only {
            sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?")
                .bind(migration.checksum.as_ref())
                .bind(migration.version)
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

pub async fn init_db(path: &Path) -> Result<SqlitePool, AppError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true);
    init_db_at(options, Some(path)).await
}

async fn init_db_at(
    options: SqliteConnectOptions,
    path: Option<&Path>,
) -> Result<SqlitePool, AppError> {
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    repair_line_ending_checksums(&pool).await?;
    if let Some(path) = path {
        backup_before_pending_migrations(&pool, path).await?;
    }
    MIGRATOR.run(&pool).await?;
    Ok(pool)
}

/// True when the database already has user tables but is missing at least one
/// embedded migration. A completely fresh database has nothing to back up.
async fn migrations_pending(pool: &SqlitePool) -> Result<bool, AppError> {
    let has_migration_table: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations')",
    )
    .fetch_one(pool)
    .await?;
    if has_migration_table == 0 {
        let has_user_tables: i64 = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations')",
        )
        .fetch_one(pool)
        .await?;
        return Ok(has_user_tables != 0);
    }

    let applied: Vec<i64> = sqlx::query_scalar("SELECT version FROM _sqlx_migrations")
        .fetch_all(pool)
        .await?;
    Ok(MIGRATOR
        .iter()
        .any(|migration| !applied.contains(&migration.version)))
}

/// Back up a consistent snapshot before any pending migration runs. The backup
/// lives next to the database in `backups/` and is rotated to the newest
/// [`BACKUP_KEEP`] files. Migration failure leaves both database and backup
/// untouched.
async fn backup_before_pending_migrations(
    pool: &SqlitePool,
    database_path: &Path,
) -> Result<Option<PathBuf>, AppError> {
    if !migrations_pending(pool).await? {
        return Ok(None);
    }

    let backup_dir = database_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(BACKUP_DIR_NAME);
    std::fs::create_dir_all(&backup_dir)?;

    let stamp: String =
        sqlx::query_scalar("SELECT strftime('%Y%m%d-%H%M%S', 'now')")
            .fetch_one(pool)
            .await?;
    let stem = format!("citeseek-v{}-{stamp}", env!("CARGO_PKG_VERSION"));
    let mut destination = backup_dir.join(format!("{stem}.db"));
    let mut suffix = 1u32;
    while destination.exists() {
        destination = backup_dir.join(format!("{stem}-{suffix}.db"));
        suffix += 1;
    }

    // VACUUM INTO writes a transactionally consistent snapshot without needing
    // to stop concurrent readers on this startup connection.
    let destination_string = destination.to_string_lossy().into_owned();
    sqlx::query("VACUUM INTO ?")
        .bind(&destination_string)
        .execute(pool)
        .await?;

    prune_old_backups(&backup_dir);
    tracing::info!(
        path = %destination.display(),
        "backup database dibuat sebelum migrasi"
    );
    Ok(Some(destination))
}

fn prune_old_backups(backup_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(backup_dir) else {
        return;
    };
    let mut backups: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("citeseek-v") && name.ends_with(".db") {
                Some((name, entry.path()))
            } else {
                None
            }
        })
        .collect();
    backups.sort_by(|a, b| a.0.cmp(&b.0));
    if backups.len() > BACKUP_KEEP {
        for (_, path) in backups.iter().take(backups.len() - BACKUP_KEEP) {
            if let Err(err) = std::fs::remove_file(path) {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "gagal menghapus backup database lama"
                );
            }
        }
    }
}

#[cfg(test)]
pub(crate) async fn test_pool() -> Result<SqlitePool, AppError> {
    let options = SqliteConnectOptions::new()
        .filename(":memory:")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    repair_line_ending_checksums(&pool).await?;
    MIGRATOR.run(&pool).await?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sha2::{Digest, Sha384};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

    use super::{MIGRATOR, repair_line_ending_checksums};
    use super::test_pool;
    use sqlx::Row;

    /// Build a database that looks like the pre-0003 release: only migrations
    /// 1 and 2 are applied and recorded in `_sqlx_migrations`.
    async fn legacy_database(path: &Path) -> SqlitePool {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE _sqlx_migrations (\
                version BIGINT PRIMARY KEY,\
                description TEXT NOT NULL,\
                installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                success BOOLEAN NOT NULL,\
                checksum BLOB NOT NULL,\
                execution_time BIGINT NOT NULL\
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        for version in [1i64, 2i64] {
            let migration = MIGRATOR.iter().find(|m| m.version == version).unwrap();
            sqlx::raw_sql(migration.sql.as_str())
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO _sqlx_migrations \
                 (version, description, success, checksum, execution_time) \
                 VALUES (?, ?, 1, ?, 0)",
            )
            .bind(version)
            .bind(migration.description.as_ref())
            .bind(migration.checksum.as_ref())
            .execute(&pool)
            .await
            .unwrap();
        }
        pool
    }

    #[tokio::test]
    async fn repairs_line_ending_checksum_drift() {
        let pool = test_pool().await.unwrap();
        let migration = MIGRATOR.iter().find(|m| m.version == 1).unwrap();
        let sql = migration.sql.as_str();
        let alternate = if sql.contains("\r\n") {
            sql.replace("\r\n", "\n")
        } else {
            sql.replace('\n', "\r\n")
        };
        let alternate_checksum = Sha384::digest(alternate.as_bytes()).to_vec();
        assert_ne!(alternate_checksum.as_slice(), migration.checksum.as_ref());

        sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = 1")
            .bind(&alternate_checksum)
            .execute(&pool)
            .await
            .unwrap();
        repair_line_ending_checksums(&pool).await.unwrap();
        let stored: Vec<u8> =
            sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored.as_slice(), migration.checksum.as_ref());
        MIGRATOR.run(&pool).await.unwrap();

        // A checksum that is not just a line-ending difference must stay
        // untouched so sqlx still reports the modified migration.
        let modified = Sha384::digest(b"modified migration").to_vec();
        sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = 2")
            .bind(&modified)
            .execute(&pool)
            .await
            .unwrap();
        repair_line_ending_checksums(&pool).await.unwrap();
        let stored: Vec<u8> =
            sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = 2")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, modified);
        assert!(MIGRATOR.run(&pool).await.is_err());
        pool.close().await;
    }

    #[tokio::test]
    async fn migrations_create_expected_tables() {
        let pool = test_pool().await.unwrap();
        let rows = sqlx::query("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations'")
            .fetch_all(&pool)
            .await
            .unwrap();
        let mut tables: Vec<String> = rows
            .into_iter()
            .map(|row| row.get::<String, _>("name"))
            .collect();
        tables.sort();
        assert_eq!(
            tables,
            vec![
                "ai_api_keys",
                "ai_providers",
                "app_settings",
                "chunks",
                "collection_papers",
                "collections",
                "embeddings",
                "history",
                "jobs",
                "oai_records",
                "oai_sync_state",
                "papers",
                "source_cache",
            ]
        );
        pool.close().await;
    }

    #[tokio::test]
    async fn foreign_keys_remove_collection_links_when_paper_is_deleted() {
        let pool = test_pool().await.unwrap();
        sqlx::query("INSERT INTO papers (id, title, authors, source) VALUES ('p1', 'T', '[]', 'openalex')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO collections (id, name) VALUES ('c1', 'C')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO collection_papers (collection_id, paper_id) VALUES ('c1', 'p1')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM papers WHERE id = 'p1'")
            .execute(&pool)
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM collection_papers WHERE collection_id = 'c1'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
        pool.close().await;
    }

    #[tokio::test]
    async fn upgrade_backs_up_legacy_database_and_preserves_user_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("citeseek.db");

        {
            let legacy = legacy_database(&path).await;
            sqlx::query(
                "INSERT INTO papers (id, title, authors, source) \
                 VALUES ('p1', 'Paper Lama', '[]', 'openalex')",
            )
            .execute(&legacy)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app_settings (key, value) VALUES ('workspace_root', '/data/papers')",
            )
            .execute(&legacy)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO ai_providers (role, provider_name, base_url, model_name) \
                 VALUES ('llm', 'OpenAI', 'https://api.openai.com/v1', 'gpt-test')",
            )
            .execute(&legacy)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO ai_api_keys (provider_id, key_label, api_key) \
                 VALUES (1, 'utama', 'sk-lama')",
            )
            .execute(&legacy)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO history (id, question, answer, sources_json, paper_ids_json) \
                 VALUES ('h1', 'tanya', 'jawab', '[]', '[]')",
            )
            .execute(&legacy)
            .await
            .unwrap();
            legacy.close().await;
        }

        let pool = super::init_db(&path).await.unwrap();

        let backups: Vec<_> = std::fs::read_dir(dir.path().join("backups"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "db"))
            .collect();
        assert_eq!(backups.len(), 1, "satu backup dibuat sebelum migrasi");

        let title: String = sqlx::query_scalar("SELECT title FROM papers WHERE id = 'p1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(title, "Paper Lama");
        let workspace: String =
            sqlx::query_scalar("SELECT value FROM app_settings WHERE key = 'workspace_root'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(workspace, "/data/papers");
        let api_key: String =
            sqlx::query_scalar("SELECT api_key FROM ai_api_keys WHERE key_label = 'utama'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(api_key, "sk-lama");
        let history_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM history WHERE id = 'h1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(history_count, 1);

        // Kolom dari migrasi baru tersedia dan bisa dipakai.
        sqlx::query("UPDATE papers SET language = 'id' WHERE id = 'p1'")
            .execute(&pool)
            .await
            .unwrap();
        let _: Option<String> =
            sqlx::query_scalar("SELECT options_json FROM ai_providers WHERE id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        let _: Option<String> =
            sqlx::query_scalar("SELECT session_title FROM history WHERE id = 'h1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        pool.close().await;

        // Membuka ulang database yang sudah termigrasi tidak menambah backup.
        let reopened = super::init_db(&path).await.unwrap();
        let backup_count = std::fs::read_dir(dir.path().join("backups"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .count();
        assert_eq!(backup_count, 1);
        reopened.close().await;
    }
}

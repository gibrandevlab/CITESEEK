// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::path::Path;

use sha2::{Digest, Sha384};
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

use crate::errors::AppError;

/// Migrations embedded at compile time. `sqlx` checksums the exact SQL bytes,
/// so a file checked out with different line endings (CRLF vs LF) looks like
/// an edited migration and aborts startup.
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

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
    init_db_with_options(options).await
}

pub(crate) async fn init_db_with_options(
    options: SqliteConnectOptions,
) -> Result<SqlitePool, AppError> {
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    repair_line_ending_checksums(&pool).await?;
    MIGRATOR.run(&pool).await?;
    Ok(pool)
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
    use sha2::{Digest, Sha384};

    use super::{MIGRATOR, repair_line_ending_checksums};
    use super::test_pool;
    use sqlx::Row;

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
                "papers",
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
}

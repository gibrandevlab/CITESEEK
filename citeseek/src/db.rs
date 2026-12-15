use std::str::FromStr;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

use crate::errors::AppError;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS papers (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    authors TEXT NOT NULL DEFAULT '[]',
    journal TEXT,
    year INTEGER,
    doi TEXT,
    abstract TEXT,
    pdf_url TEXT,
    url TEXT,
    source TEXT NOT NULL,
    cited_by_count INTEGER,
    is_preprint INTEGER NOT NULL DEFAULT 0,
    abstract_only INTEGER NOT NULL DEFAULT 0,
    file_hash TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_papers_doi ON papers(doi);
CREATE INDEX IF NOT EXISTS idx_papers_file_hash ON papers(file_hash);

CREATE TABLE IF NOT EXISTS collections (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS collection_papers (
    collection_id TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    paper_id TEXT NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (collection_id, paper_id)
);

CREATE TABLE IF NOT EXISTS chunks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    paper_id TEXT NOT NULL REFERENCES papers(id) ON DELETE CASCADE,
    page INTEGER,
    chunk_index INTEGER NOT NULL,
    text TEXT NOT NULL,
    is_abstract INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (paper_id, chunk_index)
);
CREATE INDEX IF NOT EXISTS idx_chunks_paper_id ON chunks(paper_id);

CREATE TABLE IF NOT EXISTS embeddings (
    file_hash TEXT NOT NULL,
    model TEXT NOT NULL,
    chunk_id INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
    vector BLOB NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (file_hash, model, chunk_id)
);
CREATE INDEX IF NOT EXISTS idx_embeddings_chunk_id ON embeddings(chunk_id);

CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    message TEXT NOT NULL DEFAULT '',
    error TEXT,
    result_json TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS history (
    id TEXT PRIMARY KEY,
    collection_id TEXT REFERENCES collections(id) ON DELETE CASCADE,
    kind TEXT NOT NULL DEFAULT 'search',
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    sources_json TEXT NOT NULL DEFAULT '[]',
    filters_json TEXT,
    llm_model TEXT,
    embed_model TEXT,
    paper_ids_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_history_collection ON history(collection_id);
"#;

/// Open (creating if needed) the SQLite database and apply the schema.
pub async fn init_db(path: &str) -> Result<SqlitePool, AppError> {
    let options = SqliteConnectOptions::from_str(path)?
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    sqlx::raw_sql(SCHEMA).execute(&pool).await?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::init_db;
    use sqlx::Row;

    fn temp_db_path(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("citeseek-{label}-{}-{nanos}.db", std::process::id()))
    }

    #[tokio::test]
    async fn schema_creates_expected_tables() {
        let path = temp_db_path("schema");
        let pool = init_db(path.to_str().unwrap()).await.unwrap();
        let rows = sqlx::query(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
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
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn deleting_paper_removes_collection_link() {
        let path = temp_db_path("cascade");
        let pool = init_db(path.to_str().unwrap()).await.unwrap();
        sqlx::query("INSERT INTO papers (id, title, source) VALUES ('p1', 'T', 'openalex')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO collections (id, name) VALUES ('c1', 'Topik')")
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
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM collection_papers")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}

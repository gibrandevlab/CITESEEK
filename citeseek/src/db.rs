// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::str::FromStr;

use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};

use crate::errors::AppError;

/// DDL for MySQL 8.0 (InnoDB, utf8mb4). Statements are kept separate because
/// MySQL has no `CREATE INDEX IF NOT EXISTS`; keys are defined inline with each
/// table. All indexed columns are VARCHAR, vectors use MEDIUMBLOB, and text
/// content (Markdown chunks, abstracts, answers) uses LONGTEXT.
pub const SCHEMA: &[&str] = &[
    r#"
CREATE TABLE IF NOT EXISTS `papers` (
    `id` VARCHAR(255) NOT NULL,
    `title` TEXT NOT NULL,
    `authors` LONGTEXT NOT NULL,
    `journal` VARCHAR(512) NULL,
    `year` INT NULL,
    `doi` VARCHAR(255) NULL,
    `abstract` LONGTEXT NULL,
    `pdf_url` TEXT NULL,
    `url` TEXT NULL,
    `source` VARCHAR(64) NOT NULL,
    `cited_by_count` INT NULL,
    `is_preprint` TINYINT(1) NOT NULL DEFAULT 0,
    `abstract_only` TINYINT(1) NOT NULL DEFAULT 0,
    `file_hash` VARCHAR(64) NULL,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    `updated_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    PRIMARY KEY (`id`),
    KEY `idx_papers_doi` (`doi`),
    KEY `idx_papers_file_hash` (`file_hash`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
    r#"
CREATE TABLE IF NOT EXISTS `collections` (
    `id` VARCHAR(64) NOT NULL,
    `name` VARCHAR(255) NOT NULL,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    `updated_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    PRIMARY KEY (`id`),
    UNIQUE KEY `uq_collections_name` (`name`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
    r#"
CREATE TABLE IF NOT EXISTS `collection_papers` (
    `collection_id` VARCHAR(64) NOT NULL,
    `paper_id` VARCHAR(255) NOT NULL,
    `added_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (`collection_id`, `paper_id`),
    KEY `idx_collection_papers_paper` (`paper_id`),
    CONSTRAINT `fk_collection_papers_collection`
        FOREIGN KEY (`collection_id`) REFERENCES `collections` (`id`) ON DELETE CASCADE,
    CONSTRAINT `fk_collection_papers_paper`
        FOREIGN KEY (`paper_id`) REFERENCES `papers` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
    r#"
CREATE TABLE IF NOT EXISTS `chunks` (
    `id` BIGINT NOT NULL AUTO_INCREMENT,
    `paper_id` VARCHAR(255) NOT NULL,
    `page` INT NULL,
    `chunk_index` BIGINT NOT NULL,
    `text` LONGTEXT NOT NULL,
    `is_abstract` TINYINT(1) NOT NULL DEFAULT 0,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (`id`),
    UNIQUE KEY `uq_chunks_paper_chunk` (`paper_id`, `chunk_index`),
    CONSTRAINT `fk_chunks_paper`
        FOREIGN KEY (`paper_id`) REFERENCES `papers` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
    r#"
CREATE TABLE IF NOT EXISTS `embeddings` (
    `file_hash` VARCHAR(64) NOT NULL,
    `model` VARCHAR(191) NOT NULL,
    `chunk_id` BIGINT NOT NULL,
    `vector` MEDIUMBLOB NOT NULL,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (`file_hash`, `model`, `chunk_id`),
    KEY `idx_embeddings_chunk_id` (`chunk_id`),
    CONSTRAINT `fk_embeddings_chunk`
        FOREIGN KEY (`chunk_id`) REFERENCES `chunks` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
    r#"
CREATE TABLE IF NOT EXISTS `jobs` (
    `id` VARCHAR(64) NOT NULL,
    `kind` VARCHAR(64) NOT NULL,
    `status` VARCHAR(32) NOT NULL,
    `message` TEXT NOT NULL,
    `error` TEXT NULL,
    `result_json` LONGTEXT NULL,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    `updated_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
    r#"
CREATE TABLE IF NOT EXISTS `history` (
    `id` VARCHAR(64) NOT NULL,
    `collection_id` VARCHAR(64) NULL,
    `kind` VARCHAR(32) NOT NULL DEFAULT 'search',
    `question` TEXT NOT NULL,
    `answer` LONGTEXT NOT NULL,
    `sources_json` LONGTEXT NOT NULL,
    `filters_json` TEXT NULL,
    `llm_model` VARCHAR(191) NULL,
    `embed_model` VARCHAR(191) NULL,
    `paper_ids_json` LONGTEXT NOT NULL,
    `created_at` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (`id`),
    KEY `idx_history_collection` (`collection_id`),
    CONSTRAINT `fk_history_collection`
        FOREIGN KEY (`collection_id`) REFERENCES `collections` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci
"#,
];

/// Open a MySQL pool for `database_url` (the database must already exist) and
/// apply the schema. No database or container is created here.
pub async fn init_db(database_url: &str) -> Result<MySqlPool, AppError> {
    let options = MySqlConnectOptions::from_str(database_url)?;
    init_db_with_options(options).await
}

async fn init_db_with_options(options: MySqlConnectOptions) -> Result<MySqlPool, AppError> {
    let pool = MySqlPoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    for statement in SCHEMA {
        sqlx::raw_sql(*statement).execute(&pool).await?;
    }
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::init_db_with_options;
    use sqlx::Row;
    use sqlx::mysql::{MySqlConnectOptions, MySqlPool};
    use std::str::FromStr;
    use std::sync::OnceLock;
    use tokio::sync::Mutex;

    /// Serializes schema access because all DB tests share `citeseek_test`.
    static DB_TEST_LOCK: Mutex<()> = Mutex::const_new(());

    /// Tests always connect to `citeseek_test`, never to the database named in
    /// DATABASE_URL. Without DATABASE_URL the DB-backed tests are skipped with
    /// a message so `cargo test` still works in a fresh checkout.
    fn database_url() -> Option<String> {
        static URL: OnceLock<Option<String>> = OnceLock::new();
        URL.get_or_init(|| {
            let read = |key: &str| {
                std::env::var(key)
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            };
            if let Some(url) = read("DATABASE_URL") {
                return Some(url);
            }
            dotenvy::dotenv().ok();
            read("DATABASE_URL")
        })
        .clone()
    }

    async fn test_pool() -> Option<MySqlPool> {
        let Some(url) = database_url() else {
            eprintln!(
                "tes MySQL dilewati: DATABASE_URL belum diisi; isi citeseek/.env dan buat database citeseek_test"
            );
            return None;
        };
        let options = MySqlConnectOptions::from_str(&url)
            .map(|options| options.database("citeseek_test"))
            .unwrap_or_else(|err| panic!("DATABASE_URL tidak valid: {err}"));
        let pool = init_db_with_options(options)
            .await
            .unwrap_or_else(|err| {
                panic!(
                    "gagal menyiapkan database citeseek_test: {err}; buat database itu dulu dengan sql/create_databases.sql"
                )
            });
        Some(pool)
    }

    fn unique_suffix() -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        format!("{}-{nanos}", std::process::id())
    }

    #[tokio::test]
    async fn schema_creates_expected_tables() {
        let _guard = DB_TEST_LOCK.lock().await;
        let Some(pool) = test_pool().await else {
            return;
        };
        let rows = sqlx::query(
            "SELECT TABLE_NAME FROM information_schema.tables \
             WHERE table_schema = DATABASE() AND table_name NOT LIKE '\\_%'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let mut tables: Vec<String> = rows
            .into_iter()
            .map(|row| row.get::<String, _>("TABLE_NAME"))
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
    }

    #[tokio::test]
    async fn deleting_paper_removes_collection_link() {
        let _guard = DB_TEST_LOCK.lock().await;
        let Some(pool) = test_pool().await else {
            return;
        };
        let suffix = unique_suffix();
        let paper_id = format!("p-{suffix}");
        let collection_id = format!("c-{suffix}");
        let collection_name = format!("Topik {suffix}");
        sqlx::query(
            "INSERT INTO papers (id, title, authors, source) VALUES (?, 'T', '[]', 'openalex')",
        )
        .bind(&paper_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO collections (id, name) VALUES (?, ?)")
            .bind(&collection_id)
            .bind(&collection_name)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO collection_papers (collection_id, paper_id) VALUES (?, ?)")
            .bind(&collection_id)
            .bind(&paper_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM papers WHERE id = ?")
            .bind(&paper_id)
            .execute(&pool)
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar(
            "SELECT CAST(COUNT(*) AS SIGNED) FROM collection_papers WHERE collection_id = ?",
        )
        .bind(&collection_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
        sqlx::query("DELETE FROM collections WHERE id = ?")
            .bind(&collection_id)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    #[tokio::test]
    async fn upsert_uses_on_duplicate_key_update() {
        let _guard = DB_TEST_LOCK.lock().await;
        let Some(pool) = test_pool().await else {
            return;
        };
        let suffix = unique_suffix();
        let paper_id = format!("u-{suffix}");
        sqlx::query(
            "INSERT INTO papers (id, title, authors, source) VALUES (?, 'A', '[]', 'openalex')",
        )
        .bind(&paper_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO papers (id, title, authors, source) VALUES (?, 'B', '[]', 'openalex') AS new \
             ON DUPLICATE KEY UPDATE title = new.title",
        )
        .bind(&paper_id)
        .execute(&pool)
        .await
        .unwrap();
        let title: String = sqlx::query_scalar("SELECT title FROM papers WHERE id = ?")
            .bind(&paper_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(title, "B");
        sqlx::query("DELETE FROM papers WHERE id = ?")
            .bind(&paper_id)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }

    #[tokio::test]
    async fn chunks_vectors_and_jobs_round_trip() {
        let _guard = DB_TEST_LOCK.lock().await;
        let Some(pool) = test_pool().await else {
            return;
        };
        use crate::models::{JobStatus, Paper, Source};
        use crate::store::{self, NewChunk};

        let suffix = unique_suffix();
        let paper_id = format!("v-{suffix}");
        let file_hash = format!("hash-{suffix}");
        let mut paper = Paper {
            id: Some(paper_id.clone()),
            title: "Vector paper".to_string(),
            authors: vec!["Penulis".to_string()],
            journal: Some("Jurnal".to_string()),
            year: Some(2025),
            source: Source::OpenAlex,
            file_hash: Some(file_hash.clone()),
            ..Paper::default()
        };
        let chunks = vec![
            NewChunk {
                page: Some(1),
                chunk_index: 0,
                text: "halaman satu".to_string(),
                is_abstract: false,
            },
            NewChunk {
                page: None,
                chunk_index: 1,
                text: "abstrak".to_string(),
                is_abstract: true,
            },
        ];
        let vectors = vec![vec![1.0f32, 0.0], vec![0.0f32, 1.0]];
        store::save_paper_chunks(
            &pool,
            &paper,
            &file_hash,
            "test-model",
            &chunks,
            &vectors,
        )
        .await
        .unwrap();
        assert!(
            store::paper_ingested(&pool, &paper_id, "test-model")
                .await
                .unwrap()
        );
        assert!(
            !store::paper_ingested(&pool, &paper_id, "other-model")
                .await
                .unwrap()
        );
        let stored = store::load_chunks_with_vectors(
            &pool,
            std::slice::from_ref(&paper_id),
            "test-model",
        )
            .await
            .unwrap();
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].chunk.page, Some(1));
        assert_eq!(stored[1].chunk.text, "abstrak");
        assert!(stored[1].chunk.is_abstract);
        assert_eq!(stored[0].vector, vec![1.0, 0.0]);
        let file_vectors = store::load_file_vectors(&pool, &file_hash, "test-model")
            .await
            .unwrap();
        assert_eq!(file_vectors.len(), 2);

        paper.abstract_only = true;
        store::upsert_paper(&pool, &paper).await.unwrap();
        let loaded = store::get_paper(&pool, &paper_id)
            .await
            .unwrap()
            .unwrap();
        assert!(loaded.abstract_only);
        assert_eq!(loaded.authors, vec!["Penulis".to_string()]);

        let job_id = store::create_job(&pool, "search").await.unwrap();
        let job = store::get_job(&pool, &job_id).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Queued);
        store::update_job(&pool, &job_id, JobStatus::Running, "membaca 1 dari 2 paper")
            .await
            .unwrap();
        assert_eq!(
            store::get_job(&pool, &job_id).await.unwrap().unwrap().message,
            "membaca 1 dari 2 paper"
        );
        store::finish_job(&pool, &job_id, "selesai", r#"{"answer":"ok"}"#)
            .await
            .unwrap();
        let job = store::get_job(&pool, &job_id).await.unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Done);
        assert_eq!(job.result_json.as_deref(), Some(r#"{"answer":"ok"}"#));

        sqlx::query("DELETE FROM jobs WHERE id = ?")
            .bind(&job_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM papers WHERE id = ?")
            .bind(&paper_id)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
}

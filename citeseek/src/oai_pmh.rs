// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
//! Generic OAI-PMH (`oai_dc`) harvester and XML parser.
//!
//! Designed to be reusable for any OJS / OAI-PMH 2.0 repository (starting with
//! `https://jurnal.bsi.ac.id/index.php/index/oai`). Uses `quick-xml` for
//! streaming, deterministic parsing with zero LLM calls.

use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::Client;

use crate::errors::AppError;
use crate::models::{Paper, Source};
use crate::papers::normalize_doi;

pub const JURNAL_BSI_OAI_URL: &str = "https://jurnal.bsi.ac.id/index.php/index/oai";
pub const DEFAULT_PAGE_DELAY: Duration = Duration::from_millis(500);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OaiRecord {
    pub identifier: String,
    pub datestamp: Option<String>,
    pub set_spec: Option<String>,
    pub deleted: bool,
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub abstract_text: Option<String>,
    pub journal: Option<String>,
    pub year: Option<i32>,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub pdf_url: Option<String>,
    pub language: Option<String>,
}

impl OaiRecord {
    /// Convert a harvested OAI-PMH record into a CiteSeek `Paper`.
    pub fn to_paper(&self, source: Source) -> Paper {
        Paper {
            id: Some(self.identifier.clone()),
            title: self.title.clone().unwrap_or_default(),
            authors: self.authors.clone(),
            journal: self.journal.clone(),
            year: self.year,
            doi: self.doi.clone(),
            abstract_text: self.abstract_text.clone(),
            pdf_url: None,
            url: self.url.clone(),
            source,
            cited_by_count: None,
            is_preprint: false,
            abstract_only: true,
            file_hash: None,
            pdf_rel_path: None,
            language: self.language.clone(),
            similarity: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct OaiPage {
    pub response_date: Option<String>,
    pub records: Vec<OaiRecord>,
    pub resumption_token: Option<String>,
    pub complete_list_size: Option<u64>,
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_year(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.len() >= 4 {
        trimmed[..4].parse::<i32>().ok().filter(|y| (1800..=2200).contains(y))
    } else {
        None
    }
}

fn local_name(name: &str) -> &str {
    match name.rfind(':') {
        Some(idx) => &name[idx + 1..],
        None => name,
    }
}

/// Parse an OAI-PMH `ListRecords` (`oai_dc`) XML response.
pub fn parse_list_records_xml(xml: &str) -> Result<OaiPage, AppError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut page = OaiPage::default();
    let mut current: Option<OaiRecord> = None;
    let mut in_header = false;
    let mut current_tag: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let raw_name = e.name();
                let name = local_name(raw_name.as_ref());
                match name {
                    "record" => {
                        current = Some(OaiRecord {
                            identifier: String::new(),
                            datestamp: None,
                            set_spec: None,
                            deleted: false,
                            title: None,
                            authors: Vec::new(),
                            abstract_text: None,
                            journal: None,
                            year: None,
                            doi: None,
                            url: None,
                            pdf_url: None,
                            language: None,
                        });
                    }
                    "header" => {
                        in_header = true;
                        if let Some(rec) = current.as_mut() {
                            for attr in e.attributes().flatten() {
                                if attr.key.as_ref() == "status"
                                    && attr.value.as_ref() == "deleted"
                                {
                                    rec.deleted = true;
                                }
                            }
                        }
                    }
                    "resumptionToken" => {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == "completeListSize" {
                                page.complete_list_size =
                                    attr.value.as_ref().trim().parse::<u64>().ok();
                            }
                        }
                        current_tag = Some("resumptionToken".to_string());
                    }
                    other => {
                        current_tag = Some(other.to_string());
                    }
                }
            }
            Ok(Event::Text(e)) => {
                let text = e.as_ref().to_string();
                let text = text.trim();
                if text.is_empty() {
                    continue;
                }
                if let Some(tag) = current_tag.as_deref() {
                    if tag == "responseDate" {
                        page.response_date = Some(text.to_string());
                    } else if tag == "resumptionToken" {
                        page.resumption_token = non_empty(text);
                    } else if let Some(rec) = current.as_mut() {
                        if in_header {
                            match tag {
                                "identifier" => rec.identifier = text.to_string(),
                                "datestamp" => rec.datestamp = non_empty(text),
                                "setSpec" => {
                                    if rec.set_spec.is_none() {
                                        rec.set_spec = non_empty(text);
                                    }
                                }
                                _ => {}
                            }
                        } else {
                            match tag {
                                "title" => {
                                    if rec.title.is_none() {
                                        rec.title = non_empty(text);
                                    }
                                }
                                "creator" => {
                                    if let Some(author) = non_empty(text) {
                                        rec.authors.push(author);
                                    }
                                }
                                "description" => {
                                    if rec.abstract_text.is_none() {
                                        rec.abstract_text = non_empty(text);
                                    } else if let Some(existing) = rec.abstract_text.as_mut() {
                                        if text.len() > existing.len() {
                                            *existing = text.to_string();
                                        }
                                    }
                                }
                                "source" => {
                                    if rec.journal.is_none() {
                                        let journal = text
                                            .split(';')
                                            .next()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty());
                                        rec.journal = journal.map(str::to_string);
                                    }
                                }
                                "date" => {
                                    if rec.year.is_none() {
                                        rec.year = extract_year(text);
                                    }
                                }
                                "identifier" => {
                                    if text.starts_with("http://") || text.starts_with("https://") {
                                        if rec.url.is_none() {
                                            rec.url = Some(text.to_string());
                                        }
                                    } else if let Some(doi) = normalize_doi(text) {
                                        rec.doi = Some(doi);
                                    }
                                }
                                "relation" => {
                                    if rec.pdf_url.is_none()
                                        && (text.starts_with("http://") || text.starts_with("https://"))
                                    {
                                        rec.pdf_url = Some(text.to_string());
                                    }
                                }
                                "language" => {
                                    if rec.language.is_none() {
                                        rec.language = non_empty(text);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let raw_name = e.name();
                let name = local_name(raw_name.as_ref());
                match name {
                    "header" => in_header = false,
                    "record" => {
                        if let Some(rec) = current.take() {
                            if !rec.identifier.is_empty() {
                                page.records.push(rec);
                            }
                        }
                    }
                    _ => {}
                }
                current_tag = None;
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(AppError::Internal(format!(
                    "gagal parse XML OAI-PMH: {err}"
                )));
            }
            _ => {}
        }
    }

    Ok(page)
}

/// Fetch one page of OAI-PMH `ListRecords`.
pub async fn fetch_list_records_page(
    client: &Client,
    base_url: &str,
    set: Option<&str>,
    from: Option<&str>,
    resumption_token: Option<&str>,
    user_agent: &str,
) -> Result<OaiPage, AppError> {
    let mut req = client
        .get(base_url)
        .header("User-Agent", user_agent)
        .timeout(DEFAULT_REQUEST_TIMEOUT);

    if let Some(token) = resumption_token.filter(|t| !t.trim().is_empty()) {
        req = req.query(&[("verb", "ListRecords"), ("resumptionToken", token)]);
    } else {
        let mut params = vec![("verb", "ListRecords"), ("metadataPrefix", "oai_dc")];
        if let Some(s) = set.filter(|s| !s.trim().is_empty()) {
            params.push(("set", s));
        }
        if let Some(f) = from.filter(|f| !f.trim().is_empty()) {
            params.push(("from", f));
        }
        req = req.query(&params);
    }

    let resp = req
        .send()
        .await
        .map_err(|err| AppError::Internal(format!("OAI-PMH request gagal: {err}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::Internal(format!(
            "OAI-PMH HTTP {status} dari {base_url}"
        )));
    }
    let body = resp
        .text()
        .await
        .map_err(|err| AppError::Internal(format!("gagal baca body OAI-PMH: {err}")))?;
    parse_list_records_xml(&body)
}

#[derive(Debug, Clone, Default)]
pub struct OaiSyncState {
    pub last_sync_utc: Option<String>,
    pub last_record_count: i64,
}

/// Upsert active records and delete tombstones in a single SQLite transaction.
pub async fn upsert_batch(
    pool: &sqlx::SqlitePool,
    base_url: &str,
    records: &[OaiRecord],
) -> Result<(usize, usize), AppError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| AppError::Internal(format!("gagal mulai transaksi OAI: {err}")))?;
    let mut upserted = 0usize;
    let mut deleted = 0usize;
    for rec in records {
        if rec.deleted {
            sqlx::query("DELETE FROM oai_records WHERE base_url = ? AND oai_identifier = ?")
                .bind(base_url)
                .bind(&rec.identifier)
                .execute(&mut *tx)
                .await
                .map_err(|err| AppError::Internal(format!("gagal hapus record OAI: {err}")))?;
            deleted += 1;
        } else {
            let title = rec.title.as_deref().unwrap_or("").trim();
            if title.is_empty() {
                continue;
            }
            let authors_json =
                serde_json::to_string(&rec.authors).unwrap_or_else(|_| "[]".to_string());
            sqlx::query(
                "INSERT INTO oai_records (
                    base_url, oai_identifier, set_spec, datestamp, title, authors_json,
                    abstract_text, journal, year, doi, url, pdf_url, language, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, datetime('now'))
                ON CONFLICT(base_url, oai_identifier) DO UPDATE SET
                    set_spec = excluded.set_spec,
                    datestamp = excluded.datestamp,
                    title = excluded.title,
                    authors_json = excluded.authors_json,
                    abstract_text = excluded.abstract_text,
                    journal = excluded.journal,
                    year = excluded.year,
                    doi = excluded.doi,
                    url = excluded.url,
                    pdf_url = excluded.pdf_url,
                    language = excluded.language,
                    updated_at = datetime('now')",
            )
            .bind(base_url)
            .bind(&rec.identifier)
            .bind(&rec.set_spec)
            .bind(&rec.datestamp)
            .bind(title)
            .bind(&authors_json)
            .bind(&rec.abstract_text)
            .bind(&rec.journal)
            .bind(rec.year)
            .bind(&rec.doi)
            .bind(&rec.url)
            .bind(&rec.pdf_url)
            .bind(&rec.language)
            .execute(&mut *tx)
            .await
            .map_err(|err| AppError::Internal(format!("gagal upsert record OAI: {err}")))?;
            upserted += 1;
        }
    }
    tx.commit()
        .await
        .map_err(|err| AppError::Internal(format!("gagal commit transaksi OAI: {err}")))?;
    Ok((upserted, deleted))
}

pub async fn get_sync_state(
    pool: &sqlx::SqlitePool,
    base_url: &str,
) -> Result<OaiSyncState, AppError> {
    let row: Option<(Option<String>, i64)> = sqlx::query_as(
        "SELECT last_sync_utc, last_record_count FROM oai_sync_state WHERE base_url = ?",
    )
    .bind(base_url)
    .fetch_optional(pool)
    .await
    .map_err(|err| AppError::Internal(format!("gagal baca oai_sync_state: {err}")))?;
    Ok(match row {
        Some((last_sync_utc, last_record_count)) => OaiSyncState {
            last_sync_utc,
            last_record_count,
        },
        None => OaiSyncState::default(),
    })
}

pub async fn count_local_records(
    pool: &sqlx::SqlitePool,
    base_url: &str,
) -> Result<i64, AppError> {
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM oai_records WHERE base_url = ?")
            .bind(base_url)
            .fetch_one(pool)
            .await
            .map_err(|err| AppError::Internal(format!("gagal hitung oai_records: {err}")))?;
    Ok(count)
}

pub async fn set_sync_state(
    pool: &sqlx::SqlitePool,
    base_url: &str,
    last_sync_utc: Option<&str>,
    last_record_count: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO oai_sync_state (base_url, last_sync_utc, last_record_count, updated_at)
         VALUES (?, ?, ?, datetime('now'))
         ON CONFLICT(base_url) DO UPDATE SET
             last_sync_utc = excluded.last_sync_utc,
             last_record_count = excluded.last_record_count,
             updated_at = datetime('now')",
    )
    .bind(base_url)
    .bind(last_sync_utc)
    .bind(last_record_count)
    .execute(pool)
    .await
    .map_err(|err| AppError::Internal(format!("gagal simpan oai_sync_state: {err}")))?;
    Ok(())
}

/// Escape SQL LIKE wildcard characters so user input is matched literally.
fn escape_like_pattern(token: &str) -> String {
    let mut out = String::with_capacity(token.len() + 2);
    out.push('%');
    for ch in token.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out.push('%');
    out
}

/// Multi-token parameterized SQL search over locally harvested `oai_records`.
/// Prioritizes title matches ahead of abstract-only matches.
pub async fn search_local_records(
    pool: &sqlx::SqlitePool,
    base_url: &str,
    query: &str,
    source: Source,
    limit: i64,
) -> Result<Vec<Paper>, AppError> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| t.len() >= 2)
        .take(6)
        .collect();
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let mut sql = String::from(
        "SELECT oai_identifier, title, authors_json, abstract_text, journal, year, doi, url, pdf_url, language
         FROM oai_records WHERE base_url = ?",
    );
    for _ in &tokens {
        sql.push_str(
            " AND (LOWER(title) LIKE ? ESCAPE '\\' OR LOWER(COALESCE(abstract_text, '')) LIKE ? ESCAPE '\\')",
        );
    }
    sql.push_str(" ORDER BY (CASE WHEN LOWER(title) LIKE ? ESCAPE '\\' THEN 0 ELSE 1 END), year DESC, updated_at DESC LIMIT ?");

    let mut q = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<i32>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
    >(sqlx::AssertSqlSafe(sql))
    .bind(base_url);
    for token in &tokens {
        let pattern = escape_like_pattern(token);
        q = q.bind(pattern.clone()).bind(pattern);
    }
    let title_boost = escape_like_pattern(&tokens[0]);
    let rows = q
        .bind(title_boost)
        .bind(limit.max(1))
        .fetch_all(pool)
        .await
        .map_err(|err| AppError::Internal(format!("gagal cari oai_records lokal: {err}")))?;

    Ok(rows
        .into_iter()
        .map(
            |(id, title, authors_json, abstract_text, journal, year, doi, url, pdf_url, language)| {
                let authors: Vec<String> =
                    serde_json::from_str(&authors_json).unwrap_or_default();
                Paper {
                    id: Some(id),
                    title,
                    authors,
                    journal,
                    year,
                    doi,
                    abstract_text,
                    pdf_url,
                    url,
                    source,
                    cited_by_count: None,
                    is_preprint: false,
                    abstract_only: true,
                    file_hash: None,
                    pdf_rel_path: None,
                    language,
                    similarity: None,
                }
            },
        )
        .collect())
}

/// Sync all pages from an OAI-PMH endpoint into SQLite.
/// Captures `responseDate` from the first page and ONLY updates
/// `oai_sync_state.last_sync_utc` after all pages finish with no `resumptionToken`.
pub async fn sync_endpoint(
    pool: &sqlx::SqlitePool,
    client: &Client,
    base_url: &str,
    set: Option<&str>,
    incremental: bool,
    user_agent: &str,
) -> Result<(usize, usize, i64), AppError> {
    let from = if incremental {
        get_sync_state(pool, base_url).await?.last_sync_utc
    } else {
        None
    };
    let mut token: Option<String> = None;
    let mut first_response_date: Option<String> = None;
    let mut total_upserted = 0usize;
    let mut total_deleted = 0usize;

    loop {
        let page = fetch_list_records_page(
            client,
            base_url,
            set,
            from.as_deref(),
            token.as_deref(),
            user_agent,
        )
        .await?;
        if first_response_date.is_none() {
            first_response_date = page.response_date;
        }
        let (upserted, deleted) = upsert_batch(pool, base_url, &page.records).await?;
        total_upserted += upserted;
        total_deleted += deleted;

        match page.resumption_token.filter(|t| !t.trim().is_empty()) {
            Some(next) => {
                token = Some(next);
                tokio::time::sleep(DEFAULT_PAGE_DELAY).await;
            }
            None => break,
        }
    }

    let total_local = count_local_records(pool, base_url).await?;
    set_sync_state(pool, base_url, first_response_date.as_deref(), total_local).await?;
    Ok((total_upserted, total_deleted, total_local))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_OAI_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<OAI-PMH xmlns="http://www.openarchives.org/OAI/2.0/">
  <responseDate>2026-12-27T04:11:07Z</responseDate>
  <request verb="ListRecords" metadataPrefix="oai_dc" set="simpatik">https://jurnal.bsi.ac.id/index.php/index/oai</request>
  <ListRecords>
    <record>
      <header>
        <identifier>oai:ojs.pkp.sfu.ca:article/2555</identifier>
        <datestamp>2026-04-19T05:22:55Z</datestamp>
        <setSpec>simpatik:ART</setSpec>
      </header>
      <metadata>
        <oai_dc:dc xmlns:oai_dc="http://www.openarchives.org/OAI/2.0/oai_dc/" xmlns:dc="http://purl.org/dc/elements/1.1/">
          <dc:title xml:lang="en">Perancangan Program E-Arsip Berbasis Website</dc:title>
          <dc:creator xml:lang="en">Darmawan, Geri </dc:creator>
          <dc:creator xml:lang="en">Al Kaafi, Ahmad </dc:creator>
          <dc:description xml:lang="en">Pengelolaan dokumen menggunakan sistem e-arsip berbasis database.</dc:description>
          <dc:date>2023-12-30</dc:date>
          <dc:identifier>https://jurnal.bsi.ac.id/index.php/index/article/view/2555</dc:identifier>
          <dc:identifier>10.31294/simpatik.v3i2.2555</dc:identifier>
          <dc:source xml:lang="en">Simpatik: Jurnal Sistem Informasi dan Informatika; Vol. 3 No. 2 (2023)</dc:source>
          <dc:language>en</dc:language>
        </oai_dc:dc>
      </metadata>
    </record>
    <record>
      <header status="deleted">
        <identifier>oai:ojs.pkp.sfu.ca:article/9999</identifier>
        <datestamp>2026-05-01T00:00:00Z</datestamp>
        <setSpec>simpatik:ART</setSpec>
      </header>
    </record>
    <resumptionToken expirationDate="2026-12-28T04:11:12Z" completeListSize="3048" cursor="0">abc123token</resumptionToken>
  </ListRecords>
</OAI-PMH>"#;

    #[test]
    fn parses_active_deleted_and_resumption_token() {
        let page = parse_list_records_xml(SAMPLE_OAI_XML).expect("parse should succeed");
        assert_eq!(page.response_date.as_deref(), Some("2026-12-27T04:11:07Z"));
        assert_eq!(page.complete_list_size, Some(3048));
        assert_eq!(page.resumption_token.as_deref(), Some("abc123token"));
        assert_eq!(page.records.len(), 2);

        let active = &page.records[0];
        assert!(!active.deleted);
        assert_eq!(active.identifier, "oai:ojs.pkp.sfu.ca:article/2555");
        assert_eq!(active.set_spec.as_deref(), Some("simpatik:ART"));
        assert_eq!(
            active.title.as_deref(),
            Some("Perancangan Program E-Arsip Berbasis Website")
        );
        assert_eq!(active.authors.len(), 2);
        assert_eq!(active.year, Some(2023));
        assert_eq!(active.doi.as_deref(), Some("10.31294/simpatik.v3i2.2555"));
        assert_eq!(
            active.url.as_deref(),
            Some("https://jurnal.bsi.ac.id/index.php/index/article/view/2555")
        );
        assert_eq!(
            active.journal.as_deref(),
            Some("Simpatik: Jurnal Sistem Informasi dan Informatika")
        );
        assert!(active.abstract_text.is_some());

        let deleted = &page.records[1];
        assert!(deleted.deleted);
        assert_eq!(deleted.identifier, "oai:ojs.pkp.sfu.ca:article/9999");
    }

    #[tokio::test]
    async fn db_upsert_delete_and_multiword_search() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("memory sqlite");
        sqlx::query(include_str!("../migrations/0006_oai_records.sql"))
            .execute(&pool)
            .await
            .expect("apply migration");

        let page = parse_list_records_xml(SAMPLE_OAI_XML).expect("parse xml");
        let (upserted, deleted) = upsert_batch(&pool, JURNAL_BSI_OAI_URL, &page.records)
            .await
            .expect("upsert");
        assert_eq!(upserted, 1);
        assert_eq!(deleted, 1);

        let hits = search_local_records(
            &pool,
            JURNAL_BSI_OAI_URL,
            "e-arsip database",
            Source::JurnalBsi,
            10,
        )
        .await
        .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].doi.as_deref(), Some("10.31294/simpatik.v3i2.2555"));
        assert_eq!(hits[0].source, Source::JurnalBsi);

        // Now mark that same identifier as deleted and verify it disappears.
        let tombstone = OaiRecord {
            deleted: true,
            ..page.records[0].clone()
        };
        let (_, del_count) = upsert_batch(&pool, JURNAL_BSI_OAI_URL, &[tombstone])
            .await
            .expect("delete tombstone");
        assert_eq!(del_count, 1);
        assert_eq!(count_local_records(&pool, JURNAL_BSI_OAI_URL).await.unwrap(), 0);
    }
}

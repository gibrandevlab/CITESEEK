-- OAI-PMH harvested records and incremental sync checkpoints.
CREATE TABLE IF NOT EXISTS oai_records (
    base_url TEXT NOT NULL,
    oai_identifier TEXT NOT NULL,
    set_spec TEXT,
    datestamp TEXT,
    title TEXT NOT NULL,
    authors_json TEXT NOT NULL,
    abstract_text TEXT,
    journal TEXT,
    year INTEGER,
    doi TEXT,
    url TEXT,
    pdf_url TEXT,
    language TEXT,
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (base_url, oai_identifier)
);

CREATE INDEX IF NOT EXISTS idx_oai_records_doi ON oai_records(doi);
CREATE INDEX IF NOT EXISTS idx_oai_records_base_year ON oai_records(base_url, year);

CREATE TABLE IF NOT EXISTS oai_sync_state (
    base_url TEXT PRIMARY KEY,
    last_sync_utc TEXT,
    last_record_count INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

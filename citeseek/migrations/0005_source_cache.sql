-- Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
-- Local query cache so repeated searches do not spend provider quota.
CREATE TABLE IF NOT EXISTS source_cache (
    source TEXT NOT NULL,
    query_key TEXT NOT NULL,
    papers_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (source, query_key)
);
CREATE INDEX idx_source_cache_expires ON source_cache(expires_at);

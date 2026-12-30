-- Relation Finder bundle metadata linked to a collection so multi-PDF
-- bridge chains (X -> B -> Y) retain their graph context inside /chat.
CREATE TABLE IF NOT EXISTS relation_bundles (
    id TEXT PRIMARY KEY,
    collection_id TEXT NOT NULL UNIQUE,
    concept_x TEXT NOT NULL,
    concept_y TEXT NOT NULL,
    hop_count INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL,
    edges_json TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%S', 'now')),
    FOREIGN KEY (collection_id) REFERENCES collections(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_relation_bundles_collection
    ON relation_bundles(collection_id);

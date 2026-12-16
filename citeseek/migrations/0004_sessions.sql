-- Persisted search/chat sessions reuse the existing history table.
-- Old rows keep status 'done' and a NULL results_json (legacy).
ALTER TABLE history ADD COLUMN session_title TEXT;
ALTER TABLE history ADD COLUMN status TEXT NOT NULL DEFAULT 'done';
ALTER TABLE history ADD COLUMN results_json TEXT;
CREATE INDEX idx_history_created ON history(created_at DESC);

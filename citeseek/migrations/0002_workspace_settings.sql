-- Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
ALTER TABLE papers ADD COLUMN pdf_rel_path TEXT;
ALTER TABLE papers ADD COLUMN language TEXT;

CREATE TABLE app_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

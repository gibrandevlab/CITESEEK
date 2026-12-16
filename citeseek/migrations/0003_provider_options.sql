-- Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
-- Per-provider advanced options. NULL means "all defaults" (legacy rows and
-- providers created before this migration keep working unchanged).
ALTER TABLE ai_providers ADD COLUMN options_json TEXT;

-- Phase 0 schema.
--
-- Only the two tables Phase 0 populates. The remaining ten tables in
-- AGENTS.md section 6 arrive with the phases that use them; creating all
-- twelve now would be over-building against section 1.

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS logs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    level      TEXT NOT NULL CHECK (level IN ('debug', 'info', 'warn', 'error')),
    scope      TEXT NOT NULL,
    project_id INTEGER,
    run_id     INTEGER,
    message    TEXT NOT NULL,
    data_json  TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_logs_created_at ON logs (created_at);
CREATE INDEX IF NOT EXISTS idx_logs_level ON logs (level);

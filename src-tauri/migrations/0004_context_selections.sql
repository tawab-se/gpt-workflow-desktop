-- Phase 2, W3: one row per file considered for one request, written even
-- when a file is excluded. AGENTS.md section 6, exactly.

CREATE TABLE IF NOT EXISTS context_selections (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  run_id INTEGER,
  attempt INTEGER NOT NULL DEFAULT 0,
  path TEXT NOT NULL,
  source TEXT NOT NULL CHECK (source IN ('pinned','error_trace','changeset','search','symbol_map')),
  rank_score REAL,
  token_count INTEGER NOT NULL,
  included INTEGER NOT NULL,
  excluded_reason TEXT CHECK (
    excluded_reason IS NULL OR excluded_reason IN (
      'user_excluded','denylisted','over_file_limit','over_token_limit','unreadable'
    )
  ),
  denylist_pattern TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE INDEX IF NOT EXISTS idx_context_selections_message_id ON context_selections (message_id);

-- Phase 3 schema: changesets and their edits.
--
-- AGENTS.md section 6, with one addition recorded in
-- prompts/phase-3-changesets.md decision C8: `validation_status` accepts
-- `file_exists`, the outcome of a `create` whose target already exists —
-- section 9 names that failure but section 6's list had no value for it.

CREATE TABLE IF NOT EXISTS changesets (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK (status IN ('proposed','applied','rejected','superseded','invalid')),
  summary TEXT NOT NULL,
  origin TEXT NOT NULL CHECK (origin IN ('user_request','repair')),
  repair_attempt INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  applied_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_changesets_conversation_id ON changesets (conversation_id);

CREATE TABLE IF NOT EXISTS edits (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  changeset_id INTEGER NOT NULL REFERENCES changesets(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  op TEXT NOT NULL CHECK (op IN ('create','replace','patch','delete')),
  content TEXT,
  blocks_json TEXT,
  validation_status TEXT NOT NULL CHECK (validation_status IN
    ('valid','ambiguous_match','no_match','path_escape','file_missing','file_exists')),
  order_index INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_edits_changeset_order ON edits (changeset_id, order_index);

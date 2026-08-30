-- A reverted changeset needs a status of its own.
--
-- Reverting restored the checkpoint, so the edits are no longer on disk, but
-- the changeset stayed `applied` and the interface kept showing the Applied
-- badge over files that no longer contained the change. The row and the
-- working tree disagreed.
--
-- `proposed` would be wrong (it invites applying it again, and the proposal is
-- spent), and `rejected` would be wrong (the user did approve it). This is a
-- distinct outcome: applied, then undone.
--
-- SQLite cannot alter a CHECK constraint, so the table is rebuilt. Foreign
-- keys are suspended for the swap because `edits` and `runs`
-- reference this table by id, and the ids are preserved exactly.

-- `run_id` (added by 0008) is deliberately NOT recreated here. It is restored
-- by 0021 instead, so that a database which already ran an earlier version of
-- this migration and one created fresh both end up with exactly one copy of
-- the column.

PRAGMA foreign_keys = OFF;

CREATE TABLE changesets_new (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK (status IN
    ('proposed','applied','rejected','superseded','invalid','reverted')),
  summary TEXT NOT NULL,
  origin TEXT NOT NULL CHECK (origin IN ('user_request','repair')),
  repair_attempt INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  applied_at TEXT
);

INSERT INTO changesets_new
  (id, conversation_id, project_id, status, summary, origin, repair_attempt,
   created_at, applied_at)
SELECT id, conversation_id, project_id, status, summary, origin, repair_attempt,
       created_at, applied_at
FROM changesets;

DROP TABLE changesets;
ALTER TABLE changesets_new RENAME TO changesets;

CREATE INDEX IF NOT EXISTS idx_changesets_conversation_id ON changesets (conversation_id);

-- Runs already reverted before this migration: bring their changeset in line
-- so history reads correctly rather than only new reverts being right.
UPDATE changesets
SET status = 'reverted'
WHERE status = 'applied'
  AND id IN (SELECT changeset_id FROM runs WHERE reverted_at IS NOT NULL);

PRAGMA foreign_keys = ON;

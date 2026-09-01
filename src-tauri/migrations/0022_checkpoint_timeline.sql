-- A checkpoint timeline the user can walk in both directions.
--
-- Reverting used to be one-shot and backward-only: `runs.reverted_at` is set
-- once and `AlreadyReverted` refuses a second attempt, so a project could
-- return to a checkpoint but never come forward again. Making that
-- bidirectional needs two things this schema did not hold.
--
-- 1. Both sides of every edit. `validate` already computes the file before
--    (`old_text`) and after (`new_text`) an edit, and `to_new_edits` discarded
--    both, keeping only the instruction that produced them — a whole body for
--    `create`/`replace`, but for `patch` just its `{search, replace}` anchors.
--    Anchors cannot be replayed onto a tree at a different timeline position:
--    the text they look for may not be there. Storing the resolved bodies makes
--    every edit self-contained, so a move in either direction is a write of
--    known content rather than a search.
--
--    This is also what frees the timeline from Git. Reverting a Git project ran
--    `reset --hard`, which orphans the commits a later re-apply would need, and
--    a non-Git project's snapshot only covers its own run's files. With both
--    bodies stored, neither is load-bearing: a plain folder of HTML files walks
--    the timeline exactly as a repository does.
--
-- 2. A position, not a flag. `reverted_at` is monotonic and cannot express
--    "reverted, then re-applied". `timeline_seq` numbers a project's applied
--    changesets in order so the sequence rule can be enforced: revert may jump
--    to any position, re-apply may only take the next one.
--
-- Historical rows cannot be backfilled. The resolved text of a past `patch` was
-- computed and dropped, and nothing on disk holds it, so those changesets stay
-- revert-only; the columns are nullable to say so honestly rather than
-- pretending a NULL is an empty file. Everything applied from here on carries
-- both bodies.

PRAGMA foreign_keys = OFF;

-- `create`/`replace` already store the new body in `content`, but `patch` and
-- `delete` do not, and no op stores the previous body. These two hold the
-- resolved result for every op, so the timeline never has to re-derive one.
ALTER TABLE edits ADD COLUMN pre_content TEXT;
ALTER TABLE edits ADD COLUMN resolved_content TEXT;

-- Whether each body is known, kept separate from the bodies themselves: a NULL
-- `pre_content` is ambiguous on its own, since a created file legitimately has
-- no previous content. Without this, a historical row and a newly created file
-- would be indistinguishable, and one of them is replayable while the other is
-- not.
ALTER TABLE edits ADD COLUMN bodies_captured INTEGER NOT NULL DEFAULT 0;

-- The status CHECK has to be widened for `reapplied`, and SQLite cannot alter a
-- constraint in place, so the table is rebuilt. The column list below is the
-- live one — 0005's original plus `run_id` from 0008, which 0020 dropped by
-- rebuilding from the wrong list and 0021 had to restore. Anything added to
-- `changesets` after this migration must be added here too.
CREATE TABLE changesets_new (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK (status IN
    ('proposed','applied','rejected','superseded','invalid','reverted','reapplied')),
  summary TEXT NOT NULL,
  origin TEXT NOT NULL CHECK (origin IN ('user_request','repair')),
  repair_attempt INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  applied_at TEXT,
  run_id INTEGER,
  -- The changeset's place in its project's timeline, counting applied
  -- changesets from 1. NULL for anything never applied — a proposal, a
  -- rejection, an invalid parse — because those hold no position to return to.
  timeline_seq INTEGER
);

INSERT INTO changesets_new
  (id, conversation_id, project_id, status, summary, origin, repair_attempt,
   created_at, applied_at, run_id)
SELECT id, conversation_id, project_id, status, summary, origin, repair_attempt,
       created_at, applied_at, run_id
FROM changesets;

DROP TABLE changesets;
ALTER TABLE changesets_new RENAME TO changesets;

CREATE INDEX IF NOT EXISTS idx_changesets_conversation_id ON changesets (conversation_id);
-- The timeline is read per project, in order, on every revert and re-apply.
CREATE INDEX IF NOT EXISTS idx_changesets_timeline
  ON changesets (project_id, timeline_seq);

-- Number the changesets already applied, so an existing project opens with a
-- timeline rather than a blank one. `id` is AUTOINCREMENT and never reused, so
-- it is a faithful record of the order things were applied in — `applied_at` is
-- a millisecond string and can tie.
--
-- `reverted` rows are included: they hold a real position, and excluding them
-- would renumber the rows after them and misreport what reverting to a given
-- point would undo.
UPDATE changesets
SET timeline_seq = (
  SELECT COUNT(*)
  FROM changesets AS earlier
  WHERE earlier.project_id = changesets.project_id
    AND earlier.status IN ('applied','reverted','reapplied')
    AND earlier.id <= changesets.id
)
WHERE status IN ('applied','reverted','reapplied');

PRAGMA foreign_keys = ON;

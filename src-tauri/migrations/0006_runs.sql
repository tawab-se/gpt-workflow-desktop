-- Phase 3 schema: runs and run steps, AGENTS.md section 6 exactly.
--
-- Both tables land now (decision C4) so Phase 5 extends the same rows rather
-- than altering them. Phase 3 writes only the checkpoint and apply steps and
-- marks build/start/test `skipped`.

CREATE TABLE IF NOT EXISTS runs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  changeset_id INTEGER NOT NULL REFERENCES changesets(id) ON DELETE CASCADE,
  status TEXT NOT NULL CHECK (status IN
    ('running','succeeded','failed','cancelled','budget_exceeded','attempts_exhausted')),
  checkpoint_sha TEXT,
  attempts_used INTEGER NOT NULL DEFAULT 0,
  attempts_limit INTEGER NOT NULL,
  cost_usd_total REAL NOT NULL DEFAULT 0,
  started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  ended_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_runs_project_id ON runs (project_id);
CREATE INDEX IF NOT EXISTS idx_runs_changeset_id ON runs (changeset_id);

CREATE TABLE IF NOT EXISTS run_steps (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  attempt INTEGER NOT NULL DEFAULT 0,
  stage TEXT NOT NULL CHECK (stage IN ('checkpoint','apply','build','start','test','repair')),
  status TEXT NOT NULL CHECK (status IN ('pending','running','passed','failed','skipped')),
  command TEXT,
  exit_code INTEGER,
  duration_ms INTEGER,
  output_path TEXT,
  output_excerpt TEXT
);

CREATE INDEX IF NOT EXISTS idx_run_steps_run_id ON run_steps (run_id);

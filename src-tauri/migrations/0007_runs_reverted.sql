-- Phase 4: when a run was reverted to its checkpoint (AGENTS.md section 11).
--
-- Beyond section 6's column list — prompts/phase-4-revert.md decision D3.
-- The changeset keeps its `applied` status; the run records the revert so
-- the UI never offers it twice and the fact survives a restart.
--
-- SQLite has no ADD COLUMN IF NOT EXISTS; this migration runs once, gated by
-- `user_version`, and is not idempotent on its own.

ALTER TABLE runs ADD COLUMN reverted_at TEXT;

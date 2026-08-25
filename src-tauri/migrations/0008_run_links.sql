-- Phase 5: a repair changeset belongs to a run (AGENTS.md section 8).
--
-- Beyond section 6's column list — prompts/phase-5-run-loop.md decision E6.
-- `runs.changeset_id` stays the initial proposal; every repair proposal made
-- during that run carries the run's id here, so revert (Phase 4 D1) and the
-- "files touched by the changeset under repair" rule can find them.

ALTER TABLE changesets ADD COLUMN run_id INTEGER;

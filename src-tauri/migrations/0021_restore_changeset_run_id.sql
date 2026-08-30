-- Restore `changesets.run_id`, which 0020 dropped.
--
-- 0020 rebuilt the table to widen the status CHECK constraint, but wrote the
-- new definition from 0005's original column list. `run_id` was added later,
-- by 0008, so the rebuild dropped it and every proposal afterwards failed with
-- "table changesets has no column named run_id".
--
-- This runs after 0020 in every case: a database that already applied the
-- broken 0020 is at user_version 20 and gets this next, and a fresh database
-- applies 0020 (which no longer creates the column) and then this. Either way
-- the column is added exactly once, so a plain ALTER is correct and no
-- conditional check is needed.
--
-- The previous values cannot be recovered — 0020 did not copy them. `run_id`
-- links a repair proposal to its run, so an affected repair changeset is no
-- longer listed by `list_for_run`. Nothing is corrupted, and later runs link
-- correctly.

ALTER TABLE changesets ADD COLUMN run_id INTEGER;

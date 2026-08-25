-- Phase 6: the project file-set fingerprint the symbol map was last sent
-- against, per conversation (AGENTS.md section 15 mode 1: sent on the first
-- message and whenever the project's file set has changed).
--
-- Beyond section 6's column list — prompts/phase-6-discovery.md F5.

ALTER TABLE conversations ADD COLUMN symbol_map_hash TEXT;

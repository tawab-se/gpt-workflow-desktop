-- `verify_proposal` rehearses a draft by running the project's own build or
-- test command in an isolated export. It spawns a process, so it is the most
-- consequential local call the model can make and must be in the audit trail.
-- The CHECK constraint has to admit the name first — the same gap that kept
-- `propose_changeset` unauditable until 0015.
-- Rebuild the constrained table with `verify_proposal` admitted, preserving
-- the complete history. Arguments stay metadata-only.

ALTER TABLE agent_tool_calls RENAME TO agent_tool_calls_old;

CREATE TABLE agent_tool_calls (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  run_id INTEGER REFERENCES runs(id) ON DELETE SET NULL,
  attempt INTEGER NOT NULL DEFAULT 0,
  round_index INTEGER NOT NULL,
  call_index INTEGER NOT NULL,
  provider_call_id TEXT NOT NULL,
  tool_name TEXT NOT NULL CHECK (tool_name IN (
    'list_project_files','search_project','inspect_symbols','read_project_files',
    'get_git_context','get_run_diagnostics','inspect_project_paths',
    'search_project_text','apply_patch_to_proposal','inspect_proposal',
    'update_plan','request_user_input','get_context_remaining','web_search',
    'propose_changeset','verify_proposal'
  )),
  status TEXT NOT NULL CHECK (status IN ('requested','running','completed','failed','blocked','cancelled')),
  arguments_json TEXT NOT NULL DEFAULT '{}',
  result_meta_json TEXT,
  error_code TEXT,
  error_message TEXT,
  duration_ms INTEGER,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  completed_at TEXT
);

INSERT INTO agent_tool_calls
  (id,conversation_id,message_id,run_id,attempt,round_index,call_index,
   provider_call_id,tool_name,status,arguments_json,result_meta_json,error_code,
   error_message,duration_ms,created_at,completed_at)
SELECT id,conversation_id,message_id,run_id,attempt,round_index,call_index,
       provider_call_id,tool_name,status,arguments_json,result_meta_json,error_code,
       error_message,duration_ms,created_at,completed_at
FROM agent_tool_calls_old;

DROP TABLE agent_tool_calls_old;
CREATE INDEX idx_agent_tool_calls_message_id ON agent_tool_calls (message_id, id);
CREATE UNIQUE INDEX idx_agent_tool_calls_provider_call_id ON agent_tool_calls (provider_call_id);

-- V2 bounded agent tools. Rebuild constrained tables while preserving rows.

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
    'get_git_context','get_run_diagnostics','web_search'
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

ALTER TABLE context_selections RENAME TO context_selections_old;

CREATE TABLE context_selections (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  conversation_id INTEGER NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  run_id INTEGER REFERENCES runs(id) ON DELETE SET NULL,
  attempt INTEGER NOT NULL DEFAULT 0,
  path TEXT NOT NULL,
  source TEXT NOT NULL CHECK (source IN (
    'pinned','error_trace','changeset','search','symbol_map','agent_search',
    'agent_read','agent_symbols','agent_git'
  )),
  rank_score REAL,
  token_count INTEGER NOT NULL DEFAULT 0,
  included INTEGER NOT NULL DEFAULT 0,
  excluded_reason TEXT CHECK (excluded_reason IS NULL OR excluded_reason IN (
    'user_excluded','denylisted','over_file_limit','over_token_limit','unreadable'
  )),
  denylist_pattern TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

INSERT INTO context_selections
  (id,conversation_id,message_id,run_id,attempt,path,source,rank_score,
   token_count,included,excluded_reason,denylist_pattern,created_at)
SELECT id,conversation_id,message_id,run_id,attempt,path,source,rank_score,
       token_count,included,excluded_reason,denylist_pattern,created_at
FROM context_selections_old;

DROP TABLE context_selections_old;
CREATE INDEX idx_context_selections_message_id ON context_selections (message_id);

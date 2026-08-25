-- Phase 1 schema: the project registry and its per-stage commands.
--
-- AGENTS.md section 6, `projects` and `project_commands`.

CREATE TABLE IF NOT EXISTS projects (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  root_path TEXT NOT NULL UNIQUE,
  app_url TEXT,
  instructions TEXT NOT NULL DEFAULT '',
  is_git INTEGER NOT NULL DEFAULT 0,
  discovery_enabled INTEGER NOT NULL DEFAULT 1,
  archived INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  last_opened_at TEXT
);

CREATE TABLE IF NOT EXISTS project_commands (
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  stage TEXT NOT NULL CHECK (stage IN ('build','start','test')),
  command TEXT,
  working_dir TEXT NOT NULL DEFAULT '.',
  shell TEXT NOT NULL CHECK (shell IN ('powershell','cmd','sh')),
  timeout_seconds INTEGER NOT NULL,
  readiness_url TEXT,
  readiness_timeout_seconds INTEGER,
  env_json TEXT NOT NULL DEFAULT '{}',
  enabled INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (project_id, stage)
);

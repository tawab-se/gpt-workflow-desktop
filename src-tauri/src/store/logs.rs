//! The activity log table of AGENTS.md section 18.
//!
//! Phase 0 writes rows; the app shell reads them back with an optional level
//! filter. `.jsonl` export and retention pruning are Phase 7.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::secrets;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    /// Parse a level supplied by the UI. Unknown text is not silently treated
    /// as "no filter" — the caller decides what to do with `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "debug" => Some(Level::Debug),
            "info" => Some(Level::Info),
            "warn" => Some(Level::Warn),
            "error" => Some(Level::Error),
            _ => None,
        }
    }
}

/// A row about to be written. Borrowed rather than owned so callers on the hot
/// path do not allocate.
#[derive(Debug, Clone)]
pub struct NewLog<'a> {
    pub level: Level,
    pub scope: &'a str,
    pub message: &'a str,
    pub project_id: Option<i64>,
    pub run_id: Option<i64>,
    pub data_json: Option<&'a str>,
}

impl<'a> NewLog<'a> {
    pub fn new(level: Level, scope: &'a str, message: &'a str) -> Self {
        Self {
            level,
            scope,
            message,
            project_id: None,
            run_id: None,
            data_json: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogRow {
    pub id: i64,
    pub level: String,
    pub scope: String,
    pub message: String,
    pub project_id: Option<i64>,
    pub run_id: Option<i64>,
    pub data_json: Option<String>,
    pub created_at: String,
}

/// Write one row.
///
/// Redaction happens here, at the single write path. Sections 18 and 22 forbid
/// the API key reaching a log, and a rule enforced at one chokepoint is a
/// control; the same rule spread across every caller is a hope.
pub fn append(conn: &Connection, entry: &NewLog<'_>) -> Result<i64, StoreError> {
    let message = secrets::redact(entry.message);
    let data_json = entry.data_json.map(secrets::redact);

    conn.execute(
        "INSERT INTO logs (level, scope, project_id, run_id, message, data_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            entry.level.as_str(),
            entry.scope,
            entry.project_id,
            entry.run_id,
            message,
            data_json,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Most recent rows first, optionally narrowed to one level.
///
/// The filter is a single optional level rather than a set: section 20's Logs
/// tab offers "all" plus the four levels, and a set would be a shape the UI
/// cannot produce. Project, run, and date filters arrive with Phase 7.
pub fn recent(
    conn: &Connection,
    level: Option<Level>,
    limit: u32,
) -> Result<Vec<LogRow>, StoreError> {
    // Two statements rather than one with `?2 IS NULL OR level = ?2`, because
    // the second form cannot use the level index.
    let rows = match level {
        None => {
            let mut stmt = conn.prepare(
                "SELECT id, level, scope, message, project_id, run_id, data_json, created_at
                 FROM logs ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit], map_row)?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
        Some(level) => {
            let mut stmt = conn.prepare(
                "SELECT id, level, scope, message, project_id, run_id, data_json, created_at
                 FROM logs WHERE level = ?2 ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit, level.as_str()], map_row)?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
    };
    Ok(rows)
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LogRow> {
    Ok(LogRow {
        id: row.get(0)?,
        level: row.get(1)?,
        scope: row.get(2)?,
        message: row.get(3)?,
        project_id: row.get(4)?,
        run_id: row.get(5)?,
        data_json: row.get(6)?,
        created_at: row.get(7)?,
    })
}

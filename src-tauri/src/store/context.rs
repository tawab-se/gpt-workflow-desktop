//! Context rules and context selections. AGENTS.md section 6, `context_rules`
//! and `context_selections`.
//!
//! This module owns the two tables; `context/` (business logic) calls into it
//! but never issues SQL of its own — the same split as `projects::detect` and
//! `store::projects`.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    Pin,
    Exclude,
    Deny,
}

impl RuleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleKind::Pin => "pin",
            RuleKind::Exclude => "exclude",
            RuleKind::Deny => "deny",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "pin" => Ok(RuleKind::Pin),
            "exclude" => Ok(RuleKind::Exclude),
            "deny" => Ok(RuleKind::Deny),
            _ => Err(StoreError::MalformedSetting {
                key: "context_rules.kind".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextRule {
    pub id: i64,
    pub project_id: i64,
    pub kind: RuleKind,
    pub pattern: String,
    pub builtin: bool,
    pub created_at: String,
}

pub fn list_rules(conn: &Connection, project_id: i64) -> Result<Vec<ContextRule>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, kind, pattern, builtin, created_at
         FROM context_rules WHERE project_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![project_id], map_rule_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn list_rules_by_kind(
    conn: &Connection,
    project_id: i64,
    kind: RuleKind,
) -> Result<Vec<ContextRule>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, kind, pattern, builtin, created_at
         FROM context_rules WHERE project_id = ?1 AND kind = ?2 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![project_id, kind.as_str()], map_rule_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn add_rule(
    conn: &Connection,
    project_id: i64,
    kind: RuleKind,
    pattern: &str,
) -> Result<ContextRule, StoreError> {
    conn.execute(
        "INSERT INTO context_rules (project_id, kind, pattern, builtin) VALUES (?1, ?2, ?3, 0)",
        params![project_id, kind.as_str(), pattern],
    )?;
    let id = conn.last_insert_rowid();
    get_rule(conn, id)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

pub fn get_rule(conn: &Connection, id: i64) -> Result<Option<ContextRule>, StoreError> {
    conn.query_row(
        "SELECT id, project_id, kind, pattern, builtin, created_at FROM context_rules WHERE id = ?1",
        params![id],
        map_rule_row,
    )
    .optional()
    .map_err(Into::into)
}

/// A built-in deny rule cannot be removed by the user (AGENTS.md section 15).
/// Returns `Ok(false)` rather than an error when the row is builtin, so the
/// IPC layer can turn that into a clear rejection message.
pub fn remove_rule(conn: &Connection, id: i64) -> Result<bool, StoreError> {
    let is_builtin: Option<i64> = conn
        .query_row(
            "SELECT builtin FROM context_rules WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    match is_builtin {
        None => Ok(false),
        Some(1) => Ok(false),
        Some(_) => {
            conn.execute("DELETE FROM context_rules WHERE id = ?1", params![id])?;
            Ok(true)
        }
    }
}

fn map_rule_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ContextRule> {
    let kind_raw: String = row.get(2)?;
    Ok(ContextRule {
        id: row.get(0)?,
        project_id: row.get(1)?,
        kind: RuleKind::parse(&kind_raw).map_err(|_| {
            rusqlite::Error::InvalidColumnType(2, "kind".into(), rusqlite::types::Type::Text)
        })?,
        pattern: row.get(3)?,
        builtin: row.get::<_, i64>(4)? != 0,
        created_at: row.get(5)?,
    })
}

// --- context_selections -----------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionSource {
    Pinned,
    ErrorTrace,
    Changeset,
    Search,
    SymbolMap,
    AgentSearch,
    AgentRead,
    AgentSymbols,
    AgentGit,
}

impl SelectionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SelectionSource::Pinned => "pinned",
            SelectionSource::ErrorTrace => "error_trace",
            SelectionSource::Changeset => "changeset",
            SelectionSource::Search => "search",
            SelectionSource::SymbolMap => "symbol_map",
            SelectionSource::AgentSearch => "agent_search",
            SelectionSource::AgentRead => "agent_read",
            SelectionSource::AgentSymbols => "agent_symbols",
            SelectionSource::AgentGit => "agent_git",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "pinned" => Ok(SelectionSource::Pinned),
            "error_trace" => Ok(SelectionSource::ErrorTrace),
            "changeset" => Ok(SelectionSource::Changeset),
            "search" => Ok(SelectionSource::Search),
            "symbol_map" => Ok(SelectionSource::SymbolMap),
            "agent_search" => Ok(SelectionSource::AgentSearch),
            "agent_read" => Ok(SelectionSource::AgentRead),
            "agent_symbols" => Ok(SelectionSource::AgentSymbols),
            "agent_git" => Ok(SelectionSource::AgentGit),
            _ => Err(StoreError::MalformedSetting {
                key: "context_selections.source".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExcludedReason {
    UserExcluded,
    Denylisted,
    OverFileLimit,
    OverTokenLimit,
    Unreadable,
}

impl ExcludedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ExcludedReason::UserExcluded => "user_excluded",
            ExcludedReason::Denylisted => "denylisted",
            ExcludedReason::OverFileLimit => "over_file_limit",
            ExcludedReason::OverTokenLimit => "over_token_limit",
            ExcludedReason::Unreadable => "unreadable",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "user_excluded" => Ok(ExcludedReason::UserExcluded),
            "denylisted" => Ok(ExcludedReason::Denylisted),
            "over_file_limit" => Ok(ExcludedReason::OverFileLimit),
            "over_token_limit" => Ok(ExcludedReason::OverTokenLimit),
            "unreadable" => Ok(ExcludedReason::Unreadable),
            _ => Err(StoreError::MalformedSetting {
                key: "context_selections.excluded_reason".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSelection {
    pub id: i64,
    pub conversation_id: i64,
    pub message_id: i64,
    pub run_id: Option<i64>,
    pub attempt: i64,
    pub path: String,
    pub source: SelectionSource,
    pub rank_score: Option<f64>,
    pub token_count: i64,
    pub included: bool,
    pub excluded_reason: Option<ExcludedReason>,
    pub denylist_pattern: Option<String>,
    pub created_at: String,
}

/// One row about to be written, borrowed so the resolver's hot loop does not
/// allocate a struct it immediately throws away.
#[derive(Debug, Clone)]
pub struct NewSelection<'a> {
    pub conversation_id: i64,
    pub message_id: i64,
    pub attempt: i64,
    pub run_id: Option<i64>,
    pub path: &'a str,
    pub source: SelectionSource,
    pub rank_score: Option<f64>,
    pub token_count: i64,
    pub included: bool,
    pub excluded_reason: Option<ExcludedReason>,
    pub denylist_pattern: Option<&'a str>,
}

pub fn record_selection(conn: &Connection, sel: &NewSelection<'_>) -> Result<i64, StoreError> {
    conn.execute(
        "INSERT INTO context_selections
            (conversation_id, message_id, run_id, attempt, path, source, rank_score,
             token_count, included, excluded_reason, denylist_pattern)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            sel.conversation_id,
            sel.message_id,
            sel.run_id,
            sel.attempt,
            sel.path,
            sel.source.as_str(),
            sel.rank_score,
            sel.token_count,
            sel.included as i64,
            sel.excluded_reason.map(ExcludedReason::as_str),
            sel.denylist_pattern,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// The resolved context set for one message — what `get_context_selection`
/// (AGENTS.md section 19) returns.
pub fn selections_for_message(
    conn: &Connection,
    message_id: i64,
) -> Result<Vec<ContextSelection>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, message_id, run_id, attempt, path, source,
                rank_score, token_count, included, excluded_reason, denylist_pattern, created_at
         FROM context_selections WHERE message_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![message_id], map_selection_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn map_selection_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ContextSelection> {
    let source_raw: String = row.get(6)?;
    let excluded_reason_raw: Option<String> = row.get(10)?;
    let excluded_reason = excluded_reason_raw
        .map(|raw| {
            ExcludedReason::parse(&raw).map_err(|_| {
                rusqlite::Error::InvalidColumnType(
                    10,
                    "excluded_reason".into(),
                    rusqlite::types::Type::Text,
                )
            })
        })
        .transpose()?;
    Ok(ContextSelection {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        message_id: row.get(2)?,
        run_id: row.get(3)?,
        attempt: row.get(4)?,
        path: row.get(5)?,
        source: SelectionSource::parse(&source_raw).map_err(|_| {
            rusqlite::Error::InvalidColumnType(6, "source".into(), rusqlite::types::Type::Text)
        })?,
        rank_score: row.get(7)?,
        token_count: row.get(8)?,
        included: row.get::<_, i64>(9)? != 0,
        excluded_reason,
        denylist_pattern: row.get(11)?,
        created_at: row.get(12)?,
    })
}

//! Conversations. AGENTS.md section 6, `conversations`.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: i64,
    pub project_id: i64,
    pub title: String,
    pub created_at: String,
    pub archived: bool,
}

/// Non-archived conversations for a project, most recent first.
pub fn list(conn: &Connection, project_id: i64) -> Result<Vec<Conversation>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, title, created_at, archived
         FROM conversations
         WHERE project_id = ?1 AND archived = 0
         ORDER BY id DESC",
    )?;
    let rows = stmt.query_map(params![project_id], map_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn list_archived(conn: &Connection, project_id: i64) -> Result<Vec<Conversation>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, title, created_at, archived
         FROM conversations
         WHERE project_id = ?1 AND archived = 1
         ORDER BY id DESC",
    )?;
    let rows = stmt.query_map(params![project_id], map_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Conversation>, StoreError> {
    conn.query_row(
        "SELECT id, project_id, title, created_at, archived FROM conversations WHERE id = ?1",
        params![id],
        map_row,
    )
    .optional()
    .map_err(Into::into)
}

pub fn create(conn: &Connection, project_id: i64, title: &str) -> Result<Conversation, StoreError> {
    conn.execute(
        "INSERT INTO conversations (project_id, title) VALUES (?1, ?2)",
        params![project_id, title],
    )?;
    let id = conn.last_insert_rowid();
    get(conn, id)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

pub fn archive(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE conversations SET archived = 1 WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// A genuine, permanent removal — unlike `archive`, this cannot be undone.
/// Conversations are the one exception to this app's "archive, never
/// delete" default: a project can only ever be archived, but a chat the
/// user no longer wants can be deleted outright. Every dependent row
/// (messages, attachments, context selections, changesets, agent tool
/// calls) cascades away with it via `ON DELETE CASCADE`.
pub fn delete(conn: &Connection, id: i64) -> Result<bool, StoreError> {
    Ok(conn.execute("DELETE FROM conversations WHERE id = ?1", params![id])? > 0)
}

pub fn restore(conn: &Connection, id: i64, project_id: i64) -> Result<bool, StoreError> {
    Ok(conn.execute(
        "UPDATE conversations SET archived = 0 WHERE id = ?1 AND project_id = ?2",
        params![id, project_id],
    )? > 0)
}

/// W5: the title is derived client-side (first 60 characters of the first
/// user message) and persisted here so the rail reflects it across restarts.
pub fn rename(conn: &Connection, id: i64, title: &str) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE conversations SET title = ?2 WHERE id = ?1",
        params![id, title],
    )?;
    Ok(())
}

/// Phase 6 F5: the file-set fingerprint the symbol map was last sent
/// against. `None` means it has never been sent in this conversation.
pub fn symbol_map_hash(conn: &Connection, id: i64) -> Result<Option<String>, StoreError> {
    conn.query_row(
        "SELECT symbol_map_hash FROM conversations WHERE id = ?1",
        params![id],
        |row| row.get::<_, Option<String>>(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(Into::into)
}

pub fn set_symbol_map_hash(conn: &Connection, id: i64, hash: &str) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE conversations SET symbol_map_hash = ?2 WHERE id = ?1",
        params![id, hash],
    )?;
    Ok(())
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Conversation> {
    Ok(Conversation {
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        created_at: row.get(3)?,
        archived: row.get::<_, i64>(4)? != 0,
    })
}

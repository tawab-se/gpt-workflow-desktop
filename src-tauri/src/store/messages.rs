//! Messages. AGENTS.md section 6, `messages`.
//!
//! Repair feedback is stored as a `tool_result` message (section 8) so the
//! transcript reads truthfully — Phase 5 writes those rows; Phase 2 only
//! reads/writes `user` and `assistant`.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    ToolResult,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::ToolResult => "tool_result",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "system" => Ok(Role::System),
            "user" => Ok(Role::User),
            "assistant" => Ok(Role::Assistant),
            "tool_result" => Ok(Role::ToolResult),
            _ => Err(StoreError::MalformedSetting {
                key: "messages.role".to_owned(),
                value: raw.to_owned(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: i64,
    pub conversation_id: i64,
    pub role: Role,
    pub content: String,
    pub changeset_id: Option<i64>,
    pub created_at: String,
}

/// Oldest first — transcript order.
pub fn list(conn: &Connection, conversation_id: i64) -> Result<Vec<Message>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, role, content, changeset_id, created_at
         FROM messages WHERE conversation_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![conversation_id], map_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Message>, StoreError> {
    conn.query_row(
        "SELECT id, conversation_id, role, content, changeset_id, created_at
         FROM messages WHERE id = ?1",
        params![id],
        map_row,
    )
    .optional()
    .map_err(Into::into)
}

pub fn create(
    conn: &Connection,
    conversation_id: i64,
    role: Role,
    content: &str,
) -> Result<Message, StoreError> {
    conn.execute(
        "INSERT INTO messages (conversation_id, role, content) VALUES (?1, ?2, ?3)",
        params![conversation_id, role.as_str(), content],
    )?;
    let id = conn.last_insert_rowid();
    get(conn, id)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

/// Overwrites the content of an existing row — used to fill in the assistant
/// message as its stream arrives and completes (or stops).
pub fn set_content(conn: &Connection, id: i64, content: &str) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE messages SET content = ?2 WHERE id = ?1",
        params![id, content],
    )?;
    Ok(())
}

/// Links an assistant row to the changeset parsed from its completed
/// structured output (section 6 `messages.changeset_id`).
pub fn set_changeset_id(conn: &Connection, id: i64, changeset_id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE messages SET changeset_id = ?2 WHERE id = ?1",
        params![id, changeset_id],
    )?;
    Ok(())
}

/// Changeset ids referenced by a conversation's assistant rows, for the
/// history flattening of decision C5. The model layer receives summaries,
/// never a connection.
pub fn changeset_ids(conn: &Connection, conversation_id: i64) -> Result<Vec<i64>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT changeset_id FROM messages
         WHERE conversation_id = ?1 AND changeset_id IS NOT NULL ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![conversation_id], |row| row.get::<_, i64>(0))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Message> {
    let role_raw: String = row.get(2)?;
    Ok(Message {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        role: Role::parse(&role_raw).map_err(|_| {
            rusqlite::Error::InvalidColumnType(2, "role".into(), rusqlite::types::Type::Text)
        })?,
        content: row.get(3)?,
        changeset_id: row.get(4)?,
        created_at: row.get(5)?,
    })
}

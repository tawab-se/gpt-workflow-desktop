//! Image attachments on a user message. AGENTS.md section 6, `message_attachments`.
//!
//! One row per image, keyed to the message it was sent with — a sibling
//! table to `messages`, exactly like `context_selections`, since the bytes
//! are large and only ever relevant when reading one message.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;

/// Metadata returned to the frontend — never the raw bytes, which are only
/// fetched on demand for a thumbnail or a model request (`get_attachment_data`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentMeta {
    pub id: i64,
    pub message_id: i64,
    pub mime_type: String,
    pub byte_size: i64,
    pub created_at: String,
}

/// The full row, including bytes — used to build a provider request or serve
/// a thumbnail; never sent to the frontend as a whole (§22: no unbounded
/// blob crosses the IPC boundary without a caller asking for it by id).
pub struct Attachment {
    pub id: i64,
    pub mime_type: String,
    pub data: Vec<u8>,
}

pub fn create(
    conn: &Connection,
    message_id: i64,
    mime_type: &str,
    data: &[u8],
) -> Result<AttachmentMeta, StoreError> {
    conn.execute(
        "INSERT INTO message_attachments (message_id, mime_type, data, byte_size) VALUES (?1, ?2, ?3, ?4)",
        params![message_id, mime_type, data, data.len() as i64],
    )?;
    let id = conn.last_insert_rowid();
    conn.query_row(
        "SELECT id, message_id, mime_type, byte_size, created_at FROM message_attachments WHERE id = ?1",
        params![id],
        map_meta,
    )
    .map_err(Into::into)
}

pub fn list_for_message(
    conn: &Connection,
    message_id: i64,
) -> Result<Vec<AttachmentMeta>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, message_id, mime_type, byte_size, created_at
         FROM message_attachments WHERE message_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![message_id], map_meta)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Every attachment on a message, bytes included — used to build the
/// provider request for the turn that sent them.
pub fn list_data_for_message(
    conn: &Connection,
    message_id: i64,
) -> Result<Vec<Attachment>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, mime_type, data FROM message_attachments WHERE message_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![message_id], |row| {
        Ok(Attachment {
            id: row.get(0)?,
            mime_type: row.get(1)?,
            data: row.get(2)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

pub fn get_data(conn: &Connection, id: i64) -> Result<Option<Attachment>, StoreError> {
    conn.query_row(
        "SELECT id, mime_type, data FROM message_attachments WHERE id = ?1",
        params![id],
        |row| {
            Ok(Attachment {
                id: row.get(0)?,
                mime_type: row.get(1)?,
                data: row.get(2)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn map_meta(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttachmentMeta> {
    Ok(AttachmentMeta {
        id: row.get(0)?,
        message_id: row.get(1)?,
        mime_type: row.get(2)?,
        byte_size: row.get(3)?,
        created_at: row.get(4)?,
    })
}

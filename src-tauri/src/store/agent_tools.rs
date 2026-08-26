//! Metadata-only audit trail for agent tool calls. Local file contents are
//! deliberately never accepted by this module.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolCall {
    pub id: i64,
    pub conversation_id: i64,
    pub message_id: i64,
    pub run_id: Option<i64>,
    pub attempt: i64,
    pub round_index: i64,
    pub call_index: i64,
    pub provider_call_id: String,
    pub tool_name: String,
    pub status: String,
    pub arguments_json: String,
    pub result_meta_json: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub duration_ms: Option<i64>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

pub struct NewAgentToolCall<'a> {
    pub conversation_id: i64,
    pub message_id: i64,
    pub run_id: Option<i64>,
    pub attempt: i64,
    pub round_index: i64,
    pub call_index: i64,
    pub provider_call_id: &'a str,
    pub tool_name: &'a str,
    pub arguments_json: &'a str,
}

pub fn create(conn: &Connection, call: &NewAgentToolCall<'_>) -> Result<i64, StoreError> {
    conn.execute(
        "INSERT INTO agent_tool_calls
         (conversation_id,message_id,run_id,attempt,round_index,call_index,
          provider_call_id,tool_name,status,arguments_json)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'requested',?9)",
        params![
            call.conversation_id,
            call.message_id,
            call.run_id,
            call.attempt,
            call.round_index,
            call.call_index,
            call.provider_call_id,
            call.tool_name,
            call.arguments_json
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn set_running(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE agent_tool_calls SET status='running' WHERE id=?1",
        [id],
    )?;
    Ok(())
}

pub fn finish(
    conn: &Connection,
    id: i64,
    status: &str,
    result_meta_json: Option<&str>,
    error_code: Option<&str>,
    error_message: Option<&str>,
    duration_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE agent_tool_calls SET status=?2,result_meta_json=?3,error_code=?4,
         error_message=?5,duration_ms=?6,
         completed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?1",
        params![
            id,
            status,
            result_meta_json,
            error_code,
            error_message,
            duration_ms
        ],
    )?;
    Ok(())
}

pub fn list_for_message(
    conn: &Connection,
    message_id: i64,
) -> Result<Vec<AgentToolCall>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id,conversation_id,message_id,run_id,attempt,round_index,call_index,
         provider_call_id,tool_name,status,arguments_json,result_meta_json,error_code,
         error_message,duration_ms,created_at,completed_at
         FROM agent_tool_calls WHERE message_id=?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([message_id], |row| {
        Ok(AgentToolCall {
            id: row.get(0)?,
            conversation_id: row.get(1)?,
            message_id: row.get(2)?,
            run_id: row.get(3)?,
            attempt: row.get(4)?,
            round_index: row.get(5)?,
            call_index: row.get(6)?,
            provider_call_id: row.get(7)?,
            tool_name: row.get(8)?,
            status: row.get(9)?,
            arguments_json: row.get(10)?,
            result_meta_json: row.get(11)?,
            error_code: row.get(12)?,
            error_message: row.get(13)?,
            duration_ms: row.get(14)?,
            created_at: row.get(15)?,
            completed_at: row.get(16)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

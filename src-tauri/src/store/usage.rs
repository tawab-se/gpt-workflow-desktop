//! Token and cost accounting. AGENTS.md section 6, `usage_events`; section 17.
//!
//! Phase 2 writes `cost_usd = NULL` unconditionally — there is no price table
//! until Phase 7 (decision C6). `get_usage_summary` therefore returns token
//! totals only; a dollar figure appears nowhere in this phase.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
}

/// Every provider call writes a row, with no exceptions (section 17) —
/// `cost_usd` is always NULL in this phase.
pub fn record(
    conn: &Connection,
    conversation_id: i64,
    provider: &str,
    model: &str,
    usage: &Usage,
) -> Result<i64, StoreError> {
    conn.execute(
        "INSERT INTO usage_events
            (conversation_id, provider, model, prompt_tokens, completion_tokens,
             cached_tokens, reasoning_tokens, cost_usd)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
        params![
            conversation_id,
            provider,
            model,
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens,
            usage.reasoning_tokens,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
    pub call_count: i64,
}

/// Token totals for a conversation. Dollars are Phase 7 — nothing here is
/// derived from a price, per section 17's "never show a figure not derived
/// from actual reported token counts."
pub fn summary_for_conversation(
    conn: &Connection,
    conversation_id: i64,
) -> Result<UsageSummary, StoreError> {
    conn.query_row(
        "SELECT
            COALESCE(SUM(prompt_tokens), 0),
            COALESCE(SUM(completion_tokens), 0),
            COALESCE(SUM(cached_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COUNT(*)
         FROM usage_events WHERE conversation_id = ?1",
        params![conversation_id],
        |row| {
            Ok(UsageSummary {
                prompt_tokens: row.get(0)?,
                completion_tokens: row.get(1)?,
                cached_tokens: row.get(2)?,
                reasoning_tokens: row.get(3)?,
                call_count: row.get(4)?,
            })
        },
    )
    .map_err(Into::into)
}

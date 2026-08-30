//! Token and cost accounting. AGENTS.md section 6, `usage_events`; section 17.
//!
//! Every provider call writes a row. `cost_usd` is computed at write time
//! from the price table (Phase 7 G3) and is `NULL` for an unpriced model —
//! never zero. Totals that include a `NULL` row are reported with an
//! `unpriced` count so the UI can label them rather than sum them silently
//! (G7).

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use super::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    /// Prompt tokens served from a cache read, billed at a discount. A subset
    /// of `prompt_tokens`, disjoint from `cache_write_tokens`.
    pub cached_tokens: i64,
    /// Prompt tokens written to a cache, billed at a premium. Also a subset of
    /// `prompt_tokens`.
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
}

/// Every provider call writes a row, with no exceptions (section 17).
pub fn record(
    conn: &Connection,
    conversation_id: i64,
    run_id: Option<i64>,
    provider: &str,
    model: &str,
    usage: &Usage,
    cost_usd: Option<f64>,
) -> Result<i64, StoreError> {
    conn.execute(
        "INSERT INTO usage_events
            (conversation_id, run_id, provider, model, prompt_tokens, completion_tokens,
             cached_tokens, cache_write_tokens, reasoning_tokens, cost_usd)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            conversation_id,
            run_id,
            provider,
            model,
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens,
            usage.cache_write_tokens,
            usage.reasoning_tokens,
            cost_usd,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// A cost figure with the number of calls it could not price.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostTotal {
    pub usd: f64,
    pub unpriced_calls: i64,
    pub calls: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
    pub call_count: i64,
    /// This conversation.
    pub conversation: CostTotal,
    /// Today, local time, every project (section 17 "today's total").
    pub today: CostTotal,
    /// All time, this project (section 17 "all-time total per project").
    pub project: CostTotal,
}

/// Token totals and the three section 17 cost figures for a conversation.
pub fn summary_for_conversation(
    conn: &Connection,
    conversation_id: i64,
) -> Result<UsageSummary, StoreError> {
    let (prompt, completion, cached, reasoning, calls) = conn.query_row(
        "SELECT
            COALESCE(SUM(prompt_tokens), 0),
            COALESCE(SUM(completion_tokens), 0),
            COALESCE(SUM(cached_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COUNT(*)
         FROM usage_events WHERE conversation_id = ?1",
        params![conversation_id],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        },
    )?;
    let project_id: Option<i64> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            params![conversation_id],
            |row| row.get(0),
        )
        .ok();
    Ok(UsageSummary {
        prompt_tokens: prompt,
        completion_tokens: completion,
        cached_tokens: cached,
        reasoning_tokens: reasoning,
        call_count: calls,
        conversation: cost_total(
            conn,
            "SELECT COALESCE(SUM(cost_usd), 0), SUM(cost_usd IS NULL), COUNT(*)
             FROM usage_events WHERE conversation_id = ?1",
            params![conversation_id],
        )?,
        today: cost_total_today(conn)?,
        project: match project_id {
            Some(id) => cost_total(
                conn,
                "SELECT COALESCE(SUM(u.cost_usd), 0), SUM(u.cost_usd IS NULL), COUNT(*)
                 FROM usage_events u JOIN conversations c ON c.id = u.conversation_id
                 WHERE c.project_id = ?1",
                params![id],
            )?,
            None => CostTotal::default(),
        },
    })
}

/// Section 14 `run_budget_usd`: what this run has spent so far.
pub fn cost_for_run(conn: &Connection, run_id: i64) -> Result<f64, StoreError> {
    conn.query_row(
        "SELECT COALESCE(SUM(cost_usd), 0) FROM usage_events WHERE run_id = ?1",
        params![run_id],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub fn cost_total_for_run(conn: &Connection, run_id: i64) -> Result<CostTotal, StoreError> {
    cost_total(
        conn,
        "SELECT COALESCE(SUM(cost_usd), 0), SUM(cost_usd IS NULL), COUNT(*)
         FROM usage_events WHERE run_id = ?1",
        params![run_id],
    )
}

/// Section 14 `daily_budget_usd`: today's spend, local day, every project.
/// SQLite's `localtime` modifier does the day boundary — no date crate.
pub fn cost_today(conn: &Connection) -> Result<f64, StoreError> {
    conn.query_row(
        "SELECT COALESCE(SUM(cost_usd), 0) FROM usage_events
         WHERE date(created_at, 'localtime') = date('now', 'localtime')",
        [],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub fn cost_total_today(conn: &Connection) -> Result<CostTotal, StoreError> {
    cost_total(
        conn,
        "SELECT COALESCE(SUM(cost_usd), 0), SUM(cost_usd IS NULL), COUNT(*)
         FROM usage_events WHERE date(created_at, 'localtime') = date('now', 'localtime')",
        [],
    )
}

/// Today's local date as SQLite renders it (`YYYY-MM-DD`).
pub fn local_today(conn: &Connection) -> Result<String, StoreError> {
    conn.query_row("SELECT date('now', 'localtime')", [], |row| row.get(0))
        .map_err(Into::into)
}

/// The Usage screen's top-level figures — project-scoped, not tied to any
/// open conversation, since Usage is a standalone rail destination (unlike
/// `UsageSummary`, which exists to answer "what did *this chat* cost").
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUsage {
    /// Today, local time, every project — what the daily budget guard checks.
    pub today: CostTotal,
    /// All time, this project.
    pub project: CostTotal,
}

/// The two Usage-screen totals for one project: today's spend (global, the
/// same figure the daily budget guard checks) and this project's all-time
/// spend.
pub fn project_usage(conn: &Connection, project_id: i64) -> Result<ProjectUsage, StoreError> {
    Ok(ProjectUsage {
        today: cost_total_today(conn)?,
        project: cost_total(
            conn,
            "SELECT COALESCE(SUM(u.cost_usd), 0), SUM(u.cost_usd IS NULL), COUNT(*)
             FROM usage_events u JOIN conversations c ON c.id = u.conversation_id
             WHERE c.project_id = ?1",
            params![project_id],
        )?,
    })
}

/// One model's share of a cost breakdown — the Usage screen's per-model
/// table. `unpriced_calls` and `calls` follow the same "label, never sum
/// silently" rule as `CostTotal` (G7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCost {
    pub model: String,
    pub usd: f64,
    pub unpriced_calls: i64,
    pub calls: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
}

/// Cost grouped by model, all time, for one project — the Usage screen's
/// breakdown table. Ordered by spend, highest first, so the model actually
/// driving the bill is always the first row.
pub fn cost_by_model_for_project(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<ModelCost>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT u.model,
                COALESCE(SUM(u.cost_usd), 0),
                SUM(u.cost_usd IS NULL),
                COUNT(*),
                COALESCE(SUM(u.prompt_tokens), 0),
                COALESCE(SUM(u.completion_tokens), 0)
         FROM usage_events u JOIN conversations c ON c.id = u.conversation_id
         WHERE c.project_id = ?1
         GROUP BY u.model
         ORDER BY 2 DESC",
    )?;
    let rows = stmt.query_map(params![project_id], |row| {
        Ok(ModelCost {
            model: row.get(0)?,
            usd: row.get(1)?,
            unpriced_calls: row.get::<_, Option<i64>>(2)?.unwrap_or(0),
            calls: row.get(3)?,
            prompt_tokens: row.get(4)?,
            completion_tokens: row.get(5)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn cost_total<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> Result<CostTotal, StoreError> {
    conn.query_row(sql, params, |row| {
        Ok(CostTotal {
            usd: row.get::<_, f64>(0)?,
            unpriced_calls: row.get::<_, Option<i64>>(1)?.unwrap_or(0),
            calls: row.get::<_, i64>(2)?,
        })
    })
    .map_err(Into::into)
}

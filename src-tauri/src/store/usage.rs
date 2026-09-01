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

/// The Usage screen's top-level figures.
///
/// Both span every project. The API key is configured once in App Settings and
/// every project bills the same account, so a per-project total answers a
/// question nobody asked. `project` is kept alongside so a project's share is
/// still visible.
///
/// What these figures are not: the account's spend. They are computed from the
/// token counts this app's own calls returned, so the same key used on another
/// machine or outside this app spends money no row here records — these totals
/// are a floor, and the UI says so. Reading the true figure is not an option
/// we are declining for convenience: neither OpenAI nor Anthropic exposes
/// remaining credit programmatically at any privilege level, and their
/// spend-to-date endpoints require an org-owner Admin key that can also
/// create and delete API keys and manage members.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUsage {
    /// Today, local time, every project — what the daily budget guard checks.
    pub today: CostTotal,
    /// All time, every project: what this app has spent.
    pub account: CostTotal,
    /// All time, this project — its share of the account total.
    pub project: CostTotal,
}

/// The two Usage-screen totals for one project: today's spend (global, the
/// same figure the daily budget guard checks) and this project's all-time
/// spend.
pub fn project_usage(conn: &Connection, project_id: i64) -> Result<ProjectUsage, StoreError> {
    Ok(ProjectUsage {
        today: cost_total_today(conn)?,
        account: cost_total_all_time(conn)?,
        project: cost_total(
            conn,
            "SELECT COALESCE(SUM(u.cost_usd), 0), SUM(u.cost_usd IS NULL), COUNT(*)
             FROM usage_events u JOIN conversations c ON c.id = u.conversation_id
             WHERE c.project_id = ?1",
            params![project_id],
        )?,
    })
}

/// Everything this app has spent, across every project.
pub fn cost_total_all_time(conn: &Connection) -> Result<CostTotal, StoreError> {
    cost_total(
        conn,
        "SELECT COALESCE(SUM(cost_usd), 0), SUM(cost_usd IS NULL), COUNT(*)
         FROM usage_events",
        [],
    )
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

/// Cost grouped by model, all time, across every project — the Usage screen's
/// breakdown table. Ordered by spend, highest first, so the model actually
/// driving the bill is always the first row.
///
/// Account-wide for the same reason as `ProjectUsage::account`: one API key
/// pays for every project, and a per-project breakdown cannot be reconciled
/// against the provider's own figures.
pub fn cost_by_model(conn: &Connection) -> Result<Vec<ModelCost>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT model,
                COALESCE(SUM(cost_usd), 0),
                SUM(cost_usd IS NULL),
                COUNT(*),
                COALESCE(SUM(prompt_tokens), 0),
                COALESCE(SUM(completion_tokens), 0)
         FROM usage_events
         GROUP BY model
         ORDER BY 2 DESC",
    )?;
    let rows = stmt.query_map([], |row| {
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

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// Two projects, each with its own conversation and one priced call.
    fn seeded() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO projects (id, name, root_path) VALUES (1, 'a', '/a'), (2, 'b', '/b');
             INSERT INTO conversations (id, project_id, title) VALUES (1, 1, 'x'), (2, 2, 'y');",
        )
        .unwrap();
        let usage = Usage {
            prompt_tokens: 100,
            completion_tokens: 10,
            cached_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
        };
        record(&conn, 1, None, "openai", "gpt-5.4", &usage, Some(0.10)).unwrap();
        record(&conn, 2, None, "openai", "gpt-5.4", &usage, Some(0.05)).unwrap();
        conn
    }

    /// The bug this replaced: one API key's spend split across projects, so
    /// neither figure matched the provider's own dashboard.
    #[test]
    fn the_account_total_spans_every_project() {
        let conn = seeded();
        let total = cost_total_all_time(&conn).unwrap();
        assert_eq!(total.calls, 2, "both projects' calls are counted");
        assert!((total.usd - 0.15).abs() < 1e-9, "{} != 0.15", total.usd);
    }

    #[test]
    fn a_project_still_reports_its_own_share() {
        let conn = seeded();
        let usage = project_usage(&conn, 1).unwrap();
        assert_eq!(usage.account.calls, 2, "the account sees both");
        assert_eq!(usage.project.calls, 1, "the project sees only its own");
        assert!((usage.project.usd - 0.10).abs() < 1e-9);
    }

    #[test]
    fn the_model_breakdown_spans_every_project() {
        let conn = seeded();
        let models = cost_by_model(&conn).unwrap();
        assert_eq!(models.len(), 1, "one model, both projects merged");
        assert_eq!(models[0].calls, 2);
        assert!((models[0].usd - 0.15).abs() < 1e-9);
    }

    #[test]
    fn an_unknown_project_reports_zero_without_failing() {
        // The Usage screen passes 0 when no project is selected.
        let conn = seeded();
        let usage = project_usage(&conn, 0).unwrap();
        assert_eq!(usage.project.calls, 0);
        assert_eq!(usage.account.calls, 2, "the account total still stands");
    }
}

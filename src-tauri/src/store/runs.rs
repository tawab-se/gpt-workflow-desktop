//! Runs and run steps. AGENTS.md section 6, `runs` and `run_steps`, plus
//! `reverted_at` (Phase 4 decision D3).
//!
//! Phase 3 (decision C4) writes a run with a `checkpoint` and an `apply`
//! step and marks `build`/`start`/`test` skipped. Phase 5 fills in the rest
//! of the state machine on these same rows; nothing here is Phase-3-shaped.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::constants::MAX_RUN_ROWS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    BudgetExceeded,
    AttemptsExhausted,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::BudgetExceeded => "budget_exceeded",
            RunStatus::AttemptsExhausted => "attempts_exhausted",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "running" => Ok(RunStatus::Running),
            "succeeded" => Ok(RunStatus::Succeeded),
            "failed" => Ok(RunStatus::Failed),
            "cancelled" => Ok(RunStatus::Cancelled),
            "budget_exceeded" => Ok(RunStatus::BudgetExceeded),
            "attempts_exhausted" => Ok(RunStatus::AttemptsExhausted),
            _ => Err(malformed("runs.status", raw)),
        }
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, RunStatus::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Checkpoint,
    Apply,
    Build,
    Start,
    Test,
    Repair,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Checkpoint => "checkpoint",
            Stage::Apply => "apply",
            Stage::Build => "build",
            Stage::Start => "start",
            Stage::Test => "test",
            Stage::Repair => "repair",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "checkpoint" => Ok(Stage::Checkpoint),
            "apply" => Ok(Stage::Apply),
            "build" => Ok(Stage::Build),
            "start" => Ok(Stage::Start),
            "test" => Ok(Stage::Test),
            "repair" => Ok(Stage::Repair),
            _ => Err(malformed("run_steps.stage", raw)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
}

impl StepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            StepStatus::Pending => "pending",
            StepStatus::Running => "running",
            StepStatus::Passed => "passed",
            StepStatus::Failed => "failed",
            StepStatus::Skipped => "skipped",
        }
    }

    fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "pending" => Ok(StepStatus::Pending),
            "running" => Ok(StepStatus::Running),
            "passed" => Ok(StepStatus::Passed),
            "failed" => Ok(StepStatus::Failed),
            "skipped" => Ok(StepStatus::Skipped),
            _ => Err(malformed("run_steps.status", raw)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: i64,
    pub project_id: i64,
    pub changeset_id: i64,
    pub status: RunStatus,
    pub checkpoint_sha: Option<String>,
    pub attempts_used: i64,
    pub attempts_limit: i64,
    pub cost_usd_total: f64,
    pub started_at: String,
    pub ended_at: Option<String>,
    /// Set by `mark_reverted` (section 11); `None` until Revert is clicked.
    pub reverted_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStep {
    pub id: i64,
    pub run_id: i64,
    pub attempt: i64,
    pub stage: Stage,
    pub status: StepStatus,
    pub command: Option<String>,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub output_path: Option<String>,
    pub output_excerpt: Option<String>,
}

/// One row of the Runs tab (Phase 4 D7): the run and its changeset's
/// one-line summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunListItem {
    pub run: Run,
    pub changeset_summary: String,
    /// Same precondition the card uses for Revert (Phase 4 D4).
    pub checkpoint_passed: bool,
    /// The stage strip (Phase 5 W7).
    pub steps: Vec<RunStep>,
}

const RUN_COLUMNS: &str = "id, project_id, changeset_id, status, checkpoint_sha, attempts_used,
                attempts_limit, cost_usd_total, started_at, ended_at, reverted_at";

pub fn create(
    conn: &Connection,
    project_id: i64,
    changeset_id: i64,
    attempts_limit: i64,
) -> Result<Run, StoreError> {
    conn.execute(
        "INSERT INTO runs (project_id, changeset_id, status, attempts_limit)
         VALUES (?1, ?2, 'running', ?3)",
        params![project_id, changeset_id, attempts_limit],
    )?;
    let id = conn.last_insert_rowid();
    get(conn, id)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Run>, StoreError> {
    conn.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id = ?1"),
        params![id],
        map_run,
    )
    .optional()
    .map_err(Into::into)
}

/// Project-scoped lookup for read-only Agent diagnostics. A run from another
/// project is deliberately indistinguishable from a missing run.
pub fn get_for_project(
    conn: &Connection,
    project_id: i64,
    run_id: i64,
) -> Result<Option<Run>, StoreError> {
    conn.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id = ?1 AND project_id = ?2"),
        params![run_id, project_id],
        map_run,
    )
    .optional()
    .map_err(Into::into)
}

pub fn latest_for_project(conn: &Connection, project_id: i64) -> Result<Option<Run>, StoreError> {
    conn.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM runs WHERE project_id = ?1 ORDER BY id DESC LIMIT 1"),
        params![project_id],
        map_run,
    )
    .optional()
    .map_err(Into::into)
}

/// The most recent run for a changeset — what the card shows after a
/// restart.
pub fn latest_for_changeset(
    conn: &Connection,
    changeset_id: i64,
) -> Result<Option<Run>, StoreError> {
    conn.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM runs WHERE changeset_id = ?1 ORDER BY id DESC LIMIT 1"),
        params![changeset_id],
        map_run,
    )
    .optional()
    .map_err(Into::into)
}

/// Newest first, capped at `MAX_RUN_ROWS` — the Runs tab's list.
pub fn list_for_project(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<RunListItem>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT r.id, r.project_id, r.changeset_id, r.status, r.checkpoint_sha, r.attempts_used,
                r.attempts_limit, r.cost_usd_total, r.started_at, r.ended_at, r.reverted_at,
                c.summary,
                EXISTS (SELECT 1 FROM run_steps s
                        WHERE s.run_id = r.id AND s.stage = 'checkpoint' AND s.status = 'passed')
         FROM runs r JOIN changesets c ON c.id = r.changeset_id
         WHERE r.project_id = ?1
         ORDER BY r.id DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![project_id, MAX_RUN_ROWS], |row| {
        Ok(RunListItem {
            run: map_run(row)?,
            changeset_summary: row.get(11)?,
            checkpoint_passed: row.get::<_, i64>(12)? != 0,
            steps: Vec::new(),
        })
    })?;
    let mut items = rows.collect::<Result<Vec<_>, _>>()?;
    for item in &mut items {
        item.steps = list_steps(conn, item.run.id)?;
    }
    Ok(items)
}

/// Runs still marked `running` — at startup, each is either paused on a
/// repair proposal or was interrupted (Phase 5 E10).
pub fn list_running(conn: &Connection) -> Result<Vec<Run>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RUN_COLUMNS} FROM runs WHERE status = 'running' ORDER BY id ASC"
    ))?;
    let rows = stmt.query_map([], map_run)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Whether any run for the project is still `running` — including one paused
/// on a repair proposal, which holds no in-memory slot.
pub fn has_running_for_project(conn: &Connection, project_id: i64) -> Result<bool, StoreError> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM runs WHERE project_id = ?1 AND status = 'running'",
        params![project_id],
        |row| row.get(0),
    )?;
    Ok(n > 0)
}

/// Section 8: one repair proposal, one attempt — valid or not (Phase 5 E8).
pub fn increment_attempts(conn: &Connection, id: i64) -> Result<i64, StoreError> {
    conn.execute(
        "UPDATE runs SET attempts_used = attempts_used + 1 WHERE id = ?1",
        params![id],
    )?;
    conn.query_row(
        "SELECT attempts_used FROM runs WHERE id = ?1",
        params![id],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// The stage a resumed run re-enters at: the latest failed pipeline step
/// (section 8 "from the earliest failed stage" — there is only ever one
/// failed stage per attempt, the one that stopped it).
pub fn last_failed_stage(conn: &Connection, run_id: i64) -> Result<Option<Stage>, StoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT stage FROM run_steps
             WHERE run_id = ?1 AND status = 'failed' AND stage IN ('build','start','test')
             ORDER BY id DESC LIMIT 1",
            params![run_id],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|s| Stage::parse(&s)).transpose()
}

/// The exact command a stage ran (section 12) and where its full output is.
pub fn set_step_command(
    conn: &Connection,
    step_id: i64,
    command: &str,
    output_path: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE run_steps SET command = ?2, output_path = ?3 WHERE id = ?1",
        params![step_id, command, output_path],
    )?;
    Ok(())
}

pub fn set_step_exit(
    conn: &Connection,
    step_id: i64,
    exit_code: Option<i64>,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE run_steps SET exit_code = ?2 WHERE id = ?1",
        params![step_id, exit_code],
    )?;
    Ok(())
}

/// Sets the status; a terminal status also stamps `ended_at`.
pub fn set_status(conn: &Connection, id: i64, status: RunStatus) -> Result<(), StoreError> {
    if status.is_terminal() {
        conn.execute(
            "UPDATE runs SET status = ?2, ended_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE id = ?1",
            params![id, status.as_str()],
        )?;
    } else {
        conn.execute(
            "UPDATE runs SET status = ?2 WHERE id = ?1",
            params![id, status.as_str()],
        )?;
    }
    Ok(())
}

/// `None` for a non-Git snapshot checkpoint (section 11 step 1).
pub fn set_checkpoint(conn: &Connection, id: i64, sha: Option<&str>) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE runs SET checkpoint_sha = ?2 WHERE id = ?1",
        params![id, sha],
    )?;
    Ok(())
}

/// Section 17: reconcile the run's total with a call's actual cost. Unpriced
/// calls add nothing here and are counted separately by `usage`.
pub fn add_cost(conn: &Connection, id: i64, usd: f64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE runs SET cost_usd_total = cost_usd_total + ?2 WHERE id = ?1",
        params![id, usd],
    )?;
    Ok(())
}

/// Section 11: the revert happened. Called once, after the tree is restored.
pub fn mark_reverted(conn: &Connection, id: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE runs SET reverted_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

pub fn add_step(
    conn: &Connection,
    run_id: i64,
    attempt: i64,
    stage: Stage,
    status: StepStatus,
) -> Result<i64, StoreError> {
    conn.execute(
        "INSERT INTO run_steps (run_id, attempt, stage, status) VALUES (?1, ?2, ?3, ?4)",
        params![run_id, attempt, stage.as_str(), status.as_str()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn finish_step(
    conn: &Connection,
    step_id: i64,
    status: StepStatus,
    duration_ms: i64,
    output_excerpt: Option<&str>,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE run_steps SET status = ?2, duration_ms = ?3, output_excerpt = ?4 WHERE id = ?1",
        params![step_id, status.as_str(), duration_ms, output_excerpt],
    )?;
    Ok(())
}

pub fn get_step(conn: &Connection, step_id: i64) -> Result<Option<RunStep>, StoreError> {
    conn.query_row(
        "SELECT id, run_id, attempt, stage, status, command, exit_code, duration_ms,
                output_path, output_excerpt
         FROM run_steps WHERE id = ?1",
        params![step_id],
        map_step,
    )
    .optional()
    .map_err(Into::into)
}

/// The latest failed pipeline step — its excerpt and exit code seed the
/// repeated-failure signature when a paused run resumes (Phase 5 E9).
pub fn last_failed_step(conn: &Connection, run_id: i64) -> Result<Option<RunStep>, StoreError> {
    conn.query_row(
        "SELECT id, run_id, attempt, stage, status, command, exit_code, duration_ms,
                output_path, output_excerpt
         FROM run_steps
         WHERE run_id = ?1 AND status = 'failed' AND stage IN ('build','start','test')
         ORDER BY id DESC LIMIT 1",
        params![run_id],
        map_step,
    )
    .optional()
    .map_err(Into::into)
}

pub fn list_steps(conn: &Connection, run_id: i64) -> Result<Vec<RunStep>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, run_id, attempt, stage, status, command, exit_code, duration_ms,
                output_path, output_excerpt
         FROM run_steps WHERE run_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![run_id], map_step)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

/// Whether the run's checkpoint step passed — the precondition for offering
/// Revert (Phase 4 D4). A run that failed *at* checkpoint has nothing to
/// revert to.
pub fn checkpoint_passed(conn: &Connection, run_id: i64) -> Result<bool, StoreError> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM run_steps
         WHERE run_id = ?1 AND stage = 'checkpoint' AND status = 'passed'",
        params![run_id],
        |row| row.get(0),
    )?;
    Ok(n > 0)
}

fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<Run> {
    let status_raw: String = row.get(3)?;
    Ok(Run {
        id: row.get(0)?,
        project_id: row.get(1)?,
        changeset_id: row.get(2)?,
        status: RunStatus::parse(&status_raw).map_err(|_| column_error(3, "status"))?,
        checkpoint_sha: row.get(4)?,
        attempts_used: row.get(5)?,
        attempts_limit: row.get(6)?,
        cost_usd_total: row.get(7)?,
        started_at: row.get(8)?,
        ended_at: row.get(9)?,
        reverted_at: row.get(10)?,
    })
}

fn map_step(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunStep> {
    let stage_raw: String = row.get(3)?;
    let status_raw: String = row.get(4)?;
    Ok(RunStep {
        id: row.get(0)?,
        run_id: row.get(1)?,
        attempt: row.get(2)?,
        stage: Stage::parse(&stage_raw).map_err(|_| column_error(3, "stage"))?,
        status: StepStatus::parse(&status_raw).map_err(|_| column_error(4, "status"))?,
        command: row.get(5)?,
        exit_code: row.get(6)?,
        duration_ms: row.get(7)?,
        output_path: row.get(8)?,
        output_excerpt: row.get(9)?,
    })
}

fn malformed(key: &str, value: &str) -> StoreError {
    StoreError::MalformedSetting {
        key: key.to_owned(),
        value: value.to_owned(),
    }
}

fn column_error(index: usize, name: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(index, name.into(), rusqlite::types::Type::Text)
}

//! Activity log commands.
//!
//! AGENTS.md section 18 owns the log itself; section 20's Logs tab is the only
//! reader. The query lives in `store::logs`, as section 4 requires — this
//! handler validates the level, clamps the limit, and dispatches.

use tauri::State;

use super::error::IpcError;
use crate::constants::MAX_LOG_ROWS;
use crate::store::logs::{self, Level, LogRow};
use crate::store::Db;

/// Newest first. `level` absent means every level; an unrecognised level is an
/// error rather than a silent "show everything".
#[tauri::command]
pub fn get_logs(
    db: State<'_, Db>,
    level: Option<String>,
    limit: u32,
) -> Result<Vec<LogRow>, IpcError> {
    let level = match level.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => Some(
            Level::parse(raw)
                .ok_or_else(|| IpcError::InvalidInput(format!("`{raw}` is not a log level.")))?,
        ),
    };

    let limit = limit.clamp(1, MAX_LOG_ROWS);
    Ok(db.with(|conn| logs::recent(conn, level, limit))?)
}

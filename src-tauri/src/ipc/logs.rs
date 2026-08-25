//! Activity log commands.
//!
//! AGENTS.md section 18 owns the log itself; section 20's Logs tab is the only
//! reader. The query lives in `store::logs`, as section 4 requires — these
//! handlers validate, clamp, and dispatch. Phase 7 G8: filters by level,
//! project, and run, keyset pagination, and `.jsonl` export of the current
//! filter through the save dialog, with the redaction pass run over every
//! line (section 21: the key never appears in an export).

use std::io::Write;

use serde::Deserialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

use super::error::IpcError;
use crate::constants::MAX_LOG_ROWS;
use crate::logging;
use crate::secrets;
use crate::store::logs::{self, Level, LogFilter, LogRow};
use crate::store::Db;

/// The filter as the UI sends it: level as text, ids optional.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFilterInput {
    pub level: Option<String>,
    pub project_id: Option<i64>,
    pub run_id: Option<i64>,
    pub before_id: Option<i64>,
}

impl LogFilterInput {
    fn parse(&self) -> Result<LogFilter, IpcError> {
        let level =
            match self
                .level
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => None,
                Some("all") => None,
                Some(raw) => Some(Level::parse(raw).ok_or_else(|| {
                    IpcError::InvalidInput(format!("`{raw}` is not a log level."))
                })?),
            };
        Ok(LogFilter {
            level,
            project_id: self.project_id,
            run_id: self.run_id,
            before_id: self.before_id,
        })
    }
}

/// Newest first. An unrecognised level is an error rather than a silent
/// "show everything".
#[tauri::command]
pub fn get_logs(
    db: State<'_, Db>,
    filter: LogFilterInput,
    limit: u32,
) -> Result<Vec<LogRow>, IpcError> {
    let parsed = filter.parse()?;
    let limit = limit.clamp(1, MAX_LOG_ROWS);
    Ok(db.with(|conn| logs::query(conn, &parsed, limit))?)
}

/// Section 18: export the current filter to a `.jsonl` file chosen by the
/// user. Returns the path written, or `None` if the dialog was cancelled.
/// Every line passes through `secrets::redact` again on the way out.
#[tauri::command]
pub async fn export_logs(
    app: AppHandle,
    filter: LogFilterInput,
) -> Result<Option<String>, IpcError> {
    let parsed = filter.parse()?;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_file_name("devloop-activity.jsonl")
        .add_filter("JSON Lines", &["jsonl"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    let chosen = rx
        .await
        .map_err(|_| IpcError::InvalidInput("the save dialog closed without a response".into()))?;
    let Some(path) = chosen.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };

    let db = app.state::<Db>();
    let mut file = std::fs::File::create(&path)
        .map_err(|e| IpcError::InvalidInput(format!("could not create {}: {e}", path.display())))?;
    let mut written = 0usize;
    let mut before_id: Option<i64> = None;
    loop {
        let page = db.with(|conn| {
            logs::query(
                conn,
                &LogFilter {
                    before_id,
                    ..parsed.clone()
                },
                MAX_LOG_ROWS,
            )
        })?;
        if page.is_empty() {
            break;
        }
        for row in &page {
            let line = serde_json::to_string(row).unwrap_or_default();
            let line = secrets::redact(&line);
            file.write_all(line.as_bytes())
                .and_then(|_| file.write_all(b"\n"))
                .map_err(|e| {
                    IpcError::InvalidInput(format!("could not write {}: {e}", path.display()))
                })?;
            written += 1;
        }
        before_id = page.last().map(|r| r.id);
        if page.len() < MAX_LOG_ROWS as usize {
            break;
        }
    }
    let _ = file.flush();

    logging::audit(
        &db,
        Level::Info,
        "logs",
        "activity log exported",
        Some(
            &serde_json::json!({ "path": path.display().to_string(), "rows": written }).to_string(),
        ),
    );
    Ok(Some(path.display().to_string()))
}

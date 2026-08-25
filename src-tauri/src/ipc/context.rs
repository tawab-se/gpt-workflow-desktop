//! Manual context commands: file listing, pin/exclude/deny rules, and the
//! recorded selection for a message. AGENTS.md section 19.

use tauri::State;

use super::error::IpcError;
use crate::context::denylist;
use crate::context::pins::{self, ProjectFile};
use crate::store::context::{self, ContextRule, ContextSelection, RuleKind};
use crate::store::projects;
use crate::store::Db;

#[tauri::command]
pub fn list_project_files(
    db: State<'_, Db>,
    project_id: i64,
    query: String,
) -> Result<Vec<ProjectFile>, IpcError> {
    let project = db
        .with(|conn| projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {project_id}")))?;
    Ok(pins::list_project_files(
        std::path::Path::new(&project.root_path),
        &query,
    ))
}

#[tauri::command]
pub fn list_context_rules(
    db: State<'_, Db>,
    project_id: i64,
) -> Result<Vec<ContextRule>, IpcError> {
    Ok(db.with(|conn| context::list_rules(conn, project_id))?)
}

/// Refuses a `pin` the denylist matches, with code `denylisted` and the
/// pattern in the message (W3).
#[tauri::command]
pub fn add_context_rule(
    db: State<'_, Db>,
    project_id: i64,
    kind: RuleKind,
    pattern: String,
) -> Result<ContextRule, IpcError> {
    if matches!(kind, RuleKind::Pin) {
        if let Some(matched) = denylist::matching_pattern(&pattern) {
            return Err(IpcError::Denylisted(format!(
                "`{pattern}` cannot be pinned — it matches the denylist pattern `{matched}`."
            )));
        }
    }
    Ok(db.with(|conn| context::add_rule(conn, project_id, kind, &pattern))?)
}

/// A built-in deny rule cannot be removed by the user (section 15).
#[tauri::command]
pub fn remove_context_rule(db: State<'_, Db>, id: i64) -> Result<(), IpcError> {
    let removed = db.with(|conn| context::remove_rule(conn, id))?;
    if removed {
        Ok(())
    } else {
        Err(IpcError::InvalidInput(
            "this rule is built in and cannot be removed".into(),
        ))
    }
}

#[tauri::command]
pub fn get_context_selection(
    db: State<'_, Db>,
    message_id: i64,
) -> Result<Vec<ContextSelection>, IpcError> {
    Ok(db.with(|conn| context::selections_for_message(conn, message_id))?)
}

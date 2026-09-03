//! Project registration and configuration commands. AGENTS.md section 19.

use serde::Deserialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use super::error::IpcError;
use crate::constants::{BUILD_TIMEOUT_SECONDS, START_TIMEOUT_SECONDS, TEST_TIMEOUT_SECONDS};
use crate::logging;
use crate::platform;
use crate::projects::detect::{self, DetectError, SuggestedCommand};
use crate::store::logs::Level;
use crate::store::projects::{self, NewProject, Project, ProjectCommand, Shell, Stage};
use crate::store::Db;

/// P1: invoked from Rust via `tauri-plugin-dialog`, so the webview is granted
/// nothing new — `capabilities/default.json` stays at `core:default` +
/// `opener:default`.
///
/// Returns `None` when the user cancels the picker; that is not an error.
#[tauri::command]
pub async fn pick_project_folder(app: AppHandle) -> Result<Option<String>, IpcError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |path| {
        let _ = tx.send(path);
    });

    let picked = rx.await.map_err(|_| {
        IpcError::InvalidInput("the folder picker closed without a response".into())
    })?;

    Ok(picked
        .and_then(|p| p.into_path().ok())
        .map(|p| p.display().to_string()))
}

/// Section 7's `git init` with consent, given after a one-click import (UX
/// change U3). Refused if the project is already a repository.
#[tauri::command]
pub fn init_project_git(db: State<'_, Db>, id: i64) -> Result<Project, IpcError> {
    let project = db
        .with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))?;
    if project.is_git {
        return Err(IpcError::InvalidState(
            "this project is already a Git repository".into(),
        ));
    }
    detect::git_init(std::path::Path::new(&project.root_path)).map_err(|e| {
        IpcError::InvalidInput(format!("could not initialise a Git repository: {e}"))
    })?;
    db.with(|conn| projects::set_is_git(conn, id, true))?;
    logging::audit(
        &db,
        Level::Info,
        "projects",
        "git repository initialised",
        Some(&serde_json::json!({ "id": id, "rootPath": project.root_path }).to_string()),
    );
    db.with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))
}

#[tauri::command]
pub fn list_projects(db: State<'_, Db>) -> Result<Vec<Project>, IpcError> {
    Ok(db.with(projects::list)?)
}

#[tauri::command]
pub fn list_archived_projects(db: State<'_, Db>) -> Result<Vec<Project>, IpcError> {
    Ok(db.with(projects::list_archived)?)
}

#[tauri::command]
pub fn restore_project(db: State<'_, Db>, id: i64) -> Result<Project, IpcError> {
    db.with(|conn| projects::restore(conn, id))?;
    db.with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))
}

#[tauri::command]
pub fn get_project(db: State<'_, Db>, id: i64) -> Result<Project, IpcError> {
    db.with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectInput {
    pub root_path: String,
    pub name: String,
    pub init_git: bool,
}

/// Validates the root, detects Git, offers `git init` only when the caller
/// has set `init_git` (which the UI sets only after the user ticks the
/// checkbox), inserts the project and its three default command rows, and
/// audits registration.
#[tauri::command]
pub fn create_project(
    app: AppHandle,
    db: State<'_, Db>,
    input: CreateProjectInput,
) -> Result<Project, IpcError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(IpcError::InvalidInput(
            "The project name cannot be empty.".into(),
        ));
    }

    let data_dir = platform::data_dir(&app)?;
    let root = detect::validate_root(&input.root_path, &data_dir).map_err(detect_error_to_ipc)?;
    let root_display = root.display().to_string();
    if let Some(existing) = db.with(|conn| projects::get_by_root(conn, &root_display))? {
        if !existing.archived {
            return Err(IpcError::InvalidInput(
                "This project folder has already been added to DevAssist.".into(),
            ));
        }

        // Adding a folder that is already archived restores it rather than
        // refusing.
        //
        // The old message told the user to restore it from the project
        // switcher, which no longer offers that — archiving became silent and
        // the restore control went with it, so the advice named a path that
        // does not exist and the project could not be recovered at all.
        //
        // Restoring is also what the action means: someone pointing the picker
        // at a folder they archived is asking to work on it again, and its
        // history, commands, and conversations are all still here. Creating a
        // second row for the same directory would strand them.
        db.with(|conn| projects::restore(conn, existing.id))?;
        let restored = db
            .with(|conn| projects::get(conn, existing.id))?
            .ok_or_else(|| IpcError::NotFound(format!("project {}", existing.id)))?;

        logging::audit(
            &db,
            Level::Info,
            "projects",
            "archived project restored by re-adding its folder",
            Some(
                &serde_json::json!({
                    "id": restored.id,
                    "name": restored.name,
                })
                .to_string(),
            ),
        );
        return Ok(restored);
    }

    let is_git = if input.init_git {
        detect::git_init(&root).map_err(|e| {
            IpcError::InvalidInput(format!("could not initialise a Git repository: {e}"))
        })?;
        true
    } else {
        detect::detect_git(&root)
    };

    let new = NewProject {
        name,
        root_path: &root_display,
        is_git,
    };

    // The platform's own quick shell, rather than PowerShell everywhere.
    //
    // Every project was created with `Powershell` regardless of platform,
    // which on Windows put a `powershell.exe` launch — several hundred
    // milliseconds, before `npm` even starts — in front of every stage, and on
    // Linux named a shell that is usually not installed. `cmd.exe` starts far
    // faster and runs a dev-server command perfectly well; a project needing
    // PowerShell can still be switched to it in settings.
    let project = db.with_mut(|conn| {
        projects::insert(conn, &new, default_timeout, Shell::default_for_platform())
    })?;

    let details = serde_json::json!({
        "id": project.id,
        "isGit": project.is_git,
        "rootPath": project.root_path,
    })
    .to_string();
    logging::audit(
        &db,
        Level::Info,
        "projects",
        "project registered",
        Some(&details),
    );

    Ok(project)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProjectInput {
    pub id: i64,
    pub name: String,
    pub app_url: Option<String>,
    pub instructions: String,
    pub discovery_enabled: bool,
}

#[tauri::command]
pub fn update_project(db: State<'_, Db>, input: UpdateProjectInput) -> Result<Project, IpcError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(IpcError::InvalidInput(
            "The project name cannot be empty.".into(),
        ));
    }

    let app_url = match input.app_url.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(url) => {
            if !is_http_url(url) {
                return Err(IpcError::InvalidInput(
                    "The app URL must start with http:// or https://.".into(),
                ));
            }
            Some(url)
        }
    };

    db.with(|conn| {
        projects::update(
            conn,
            input.id,
            name,
            app_url,
            &input.instructions,
            input.discovery_enabled,
        )
    })?;

    db.with(|conn| projects::get(conn, input.id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {}", input.id)))
}

#[tauri::command]
pub fn archive_project(db: State<'_, Db>, id: i64) -> Result<(), IpcError> {
    db.with(|conn| projects::archive(conn, id))?;
    logging::audit(
        &db,
        Level::Info,
        "projects",
        "project archived",
        Some(&serde_json::json!({ "id": id }).to_string()),
    );
    Ok(())
}

/// Suggestion only — never executes anything (AGENTS.md section 19).
#[tauri::command]
pub fn detect_project_commands(
    id: i64,
    db: State<'_, Db>,
) -> Result<Vec<SuggestedCommand>, IpcError> {
    let project = db
        .with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))?;
    Ok(detect::suggest_commands(std::path::Path::new(
        &project.root_path,
    )))
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderInspection {
    pub is_git: bool,
    pub commands: Vec<SuggestedCommand>,
    /// The address this stack serves on by default, so a new project starts
    /// with its app URL filled in rather than blank. `None` when the stack is
    /// unrecognised, because a wrong guess is worse than an empty field.
    pub app_url: Option<String>,
}

/// The same detection `create_project` runs internally, exposed against a raw
/// path so the Add Project dialog (W6) can show Git status and command
/// suggestions between "choose folder" and "add project" — before a project
/// row exists to key `detect_project_commands` off of. Suggestion only, like
/// its sibling: never executes anything, never writes anything.
#[tauri::command]
pub fn inspect_project_folder(
    app: AppHandle,
    root_path: String,
) -> Result<FolderInspection, IpcError> {
    let data_dir = platform::data_dir(&app)?;
    let root = detect::validate_root(&root_path, &data_dir).map_err(detect_error_to_ipc)?;
    let commands = detect::suggest_commands(&root);
    Ok(FolderInspection {
        is_git: detect::detect_git(&root),
        app_url: detect::suggested_app_url(&root, &commands),
        commands,
    })
}

#[tauri::command]
pub fn get_project_commands(db: State<'_, Db>, id: i64) -> Result<Vec<ProjectCommand>, IpcError> {
    Ok(db.with(|conn| projects::commands_for(conn, id))?)
}

#[tauri::command]
pub fn update_project_commands(
    db: State<'_, Db>,
    id: i64,
    commands: Vec<ProjectCommand>,
) -> Result<Vec<ProjectCommand>, IpcError> {
    let project = db
        .with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))?;
    let root = std::path::Path::new(&project.root_path);

    for cmd in &commands {
        validate_command(root, cmd)?;
    }

    db.with_mut(|conn| projects::upsert_commands(conn, id, &commands))?;

    let saved = db.with(|conn| projects::commands_for(conn, id))?;
    Ok(saved)
}

/// Opens the project's folder in the OS file manager. Rust-side and validated
/// against the registered root, per section 22's rule against exposing a path
/// outside a registered project.
#[tauri::command]
pub fn open_project_folder(app: AppHandle, db: State<'_, Db>, id: i64) -> Result<(), IpcError> {
    use tauri_plugin_opener::OpenerExt;

    let project = db
        .with(|conn| projects::get(conn, id))?
        .ok_or_else(|| IpcError::NotFound(format!("project {id}")))?;
    app.opener().open_path(&project.root_path, None::<&str>)?;
    Ok(())
}

/// Same canonicalisation rule as section 9: `working_dir` must resolve inside
/// `root_path`. `readiness_url` must be `http(s)` if present. `env_json` must
/// parse as a flat string-to-string object. `timeout_seconds` must be >= 1.
fn validate_command(root: &std::path::Path, cmd: &ProjectCommand) -> Result<(), IpcError> {
    let joined = root.join(&cmd.working_dir);
    let resolved = joined.canonicalize().map_err(|_| {
        IpcError::PathRejected(format!(
            "working directory `{}` does not resolve to a real path",
            cmd.working_dir
        ))
    })?;
    let canonical_root = root.canonicalize().map_err(|_| {
        IpcError::PathRejected("the project's root path could not be resolved".into())
    })?;
    if !resolved.starts_with(&canonical_root) {
        return Err(IpcError::PathRejected(format!(
            "working directory `{}` is outside the project root",
            cmd.working_dir
        )));
    }

    if let Some(url) = cmd.readiness_url.as_deref() {
        if !url.trim().is_empty() && !is_http_url(url.trim()) {
            return Err(IpcError::InvalidInput(
                "The readiness URL must start with http:// or https://.".into(),
            ));
        }
    }

    match serde_json::from_str::<serde_json::Value>(&cmd.env_json) {
        Ok(serde_json::Value::Object(map)) => {
            if !map.values().all(|v| v.is_string()) {
                return Err(IpcError::InvalidInput(
                    "Environment variables must be a flat object of string values.".into(),
                ));
            }
        }
        _ => {
            return Err(IpcError::InvalidInput(
                "Environment variables must be a flat JSON object of string values.".into(),
            ));
        }
    }

    if cmd.timeout_seconds < 1 {
        return Err(IpcError::InvalidInput(
            "The timeout must be at least 1 second.".into(),
        ));
    }

    Ok(())
}

fn default_timeout(stage: Stage) -> i64 {
    match stage {
        Stage::Build => BUILD_TIMEOUT_SECONDS as i64,
        Stage::Start => START_TIMEOUT_SECONDS as i64,
        Stage::Test => TEST_TIMEOUT_SECONDS as i64,
    }
}

fn is_http_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            !rest.is_empty() && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        }
        None => false,
    }
}

fn detect_error_to_ipc(err: DetectError) -> IpcError {
    match err {
        DetectError::NotFound(_)
        | DetectError::NotADirectory(_)
        | DetectError::Canonicalize { .. } => IpcError::InvalidInput(err.to_string()),
        DetectError::ContainsAppData => IpcError::PathRejected(err.to_string()),
    }
}

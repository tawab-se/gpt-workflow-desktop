//! Handing a URL or a path to the OS shell.
//!
//! Section 22: "Never open a URL whose scheme is not `http` or `https`." The
//! check is here rather than in the UI, and the opener plugin is invoked from
//! Rust, so the webview keeps the minimum capability set and cannot reach the
//! shell with a string of its own. Paths (Phase 5 W6) are accepted only under
//! DevLoop's own data directory or a registered project root.

use std::path::Path;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use super::error::IpcError;
use crate::logging;
use crate::platform;
use crate::store::logs::Level;
use crate::store::projects;
use crate::store::Db;

/// Open the running application in the user's default browser.
///
/// Wired to the Open App button, which only becomes enabled after a successful
/// run (Phase 5).
#[tauri::command]
pub fn open_app_url(app: AppHandle, db: State<'_, Db>, url: String) -> Result<(), IpcError> {
    let url = url.trim();
    if !is_http_url(url) {
        return Err(IpcError::InvalidInput(
            "Only http:// and https:// addresses can be opened.".into(),
        ));
    }

    app.opener().open_url(url, None::<&str>)?;

    let details = serde_json::json!({ "url": url }).to_string();
    logging::audit(
        &db,
        Level::Info,
        "app",
        "opened an address in the default browser",
        Some(&details),
    );
    Ok(())
}

/// Whether the project's app URL currently answers. The canvas cannot learn
/// this from an iframe: a cross-origin frame reports `load` even for a 404 and
/// its location cannot be read. Any HTTP response means something is serving;
/// a transport error means nothing is.
///
/// Deliberately unlogged: this is polled while the canvas is open, and section
/// 18 keeps the activity log meaningful.
#[tauri::command]
pub async fn check_app_url(url: String) -> Result<bool, IpcError> {
    let url = url.trim().to_owned();
    if !is_http_url(&url) {
        return Err(IpcError::InvalidInput(
            "Only http:// and https:// addresses can be checked.".into(),
        ));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
        .map_err(|error| IpcError::InvalidInput(error.to_string()))?;
    Ok(client.get(&url).send().await.is_ok())
}

/// Reveal a file DevLoop produced — a stage's full log under the runs
/// directory — or a file inside a registered project. Anything else is
/// refused (section 22).
#[tauri::command]
pub fn open_path(app: AppHandle, db: State<'_, Db>, path: String) -> Result<(), IpcError> {
    let requested = Path::new(path.trim());
    let canonical = requested
        .canonicalize()
        .map_err(|_| IpcError::PathRejected(format!("`{path}` does not exist")))?;

    let data_dir = platform::data_dir(&app)?
        .canonicalize()
        .map_err(|e| IpcError::PathRejected(e.to_string()))?;
    let mut allowed = canonical.starts_with(&data_dir);
    if !allowed {
        for project in db.with(projects::list)? {
            if let Ok(root) = Path::new(&project.root_path).canonicalize() {
                if canonical.starts_with(&root) {
                    allowed = true;
                    break;
                }
            }
        }
    }
    if !allowed {
        return Err(IpcError::PathRejected(
            "Only files under DevLoop's data directory or a registered project can be opened."
                .into(),
        ));
    }

    app.opener().reveal_item_in_dir(&canonical).or_else(|_| {
        app.opener()
            .open_path(canonical.display().to_string(), None::<&str>)
    })?;
    logging::audit(
        &db,
        Level::Info,
        "app",
        "revealed a file",
        Some(&serde_json::json!({ "path": canonical.display().to_string() }).to_string()),
    );
    Ok(())
}

/// Open the folder holding the rolling `tracing` log files (section 19).
#[tauri::command]
pub fn open_log_file(app: AppHandle, db: State<'_, Db>) -> Result<(), IpcError> {
    let logs_dir = platform::logs_dir(&app)?;
    app.opener()
        .open_path(logs_dir.display().to_string(), None::<&str>)?;
    logging::audit(&db, Level::Info, "app", "opened the log folder", None);
    Ok(())
}

/// Scheme test on the whole prefix, not a `starts_with` on the two literals.
/// `starts_with` would wave through `https:/@evil` and reject a perfectly
/// valid uppercase `HTTPS://`.
fn is_http_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            !rest.is_empty() && matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        }
        None => false,
    }
}

//! Handing a URL to the OS shell.
//!
//! Section 22: "Never open a URL whose scheme is not `http` or `https`." The
//! check is here rather than in the UI, and the opener plugin is invoked from
//! Rust, so the webview keeps the minimum capability set and cannot reach the
//! shell with a string of its own.

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use super::error::IpcError;
use crate::logging;
use crate::store::logs::Level;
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

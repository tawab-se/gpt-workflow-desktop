//! Starting and stopping the built-in static server for a project that has no
//! dev server of its own (see `crate::preview`).

use serde::Serialize;
use tauri::State;

use super::error::IpcError;
use crate::preview::{self, PreviewServers};
use crate::store::projects::Stage;
use crate::store::Db;

/// What the preview can offer a project with no address of its own.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaticPreview {
    /// The loopback address the project is now served on.
    pub url: Option<String>,
    /// Why there is nothing to serve, for the pane to show instead.
    pub reason: Option<String>,
}

impl StaticPreview {
    fn nothing(reason: &str) -> Self {
        Self {
            url: None,
            reason: Some(reason.to_owned()),
        }
    }
}

/// Serve this project's static files, if serving them is the right thing to do.
///
/// A project with a start command runs its own server and must not be shadowed
/// by this one: its pages are built on request, and a directory listing of the
/// source would be worse than an honest "start it first".
#[tauri::command]
pub async fn start_preview_server(
    project_id: i64,
    db: State<'_, Db>,
    servers: State<'_, PreviewServers>,
) -> Result<StaticPreview, IpcError> {
    let project = db
        .with(|conn| crate::store::projects::get(conn, project_id))?
        .ok_or_else(|| IpcError::InvalidInput("That project is not registered.".into()))?;

    let has_start = db
        .with(|conn| crate::store::projects::commands_for(conn, project_id))?
        .into_iter()
        .any(|command| {
            command.stage == Stage::Start
                && command
                    .command
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty())
        });
    if has_start {
        return Ok(StaticPreview::nothing(
            "This project runs its own server. Start it, and the preview will follow the address it reports.",
        ));
    }

    let root = std::path::Path::new(&project.root_path);
    let Some(site) = preview::site_root(root) else {
        return Ok(StaticPreview::nothing(
            "This project has no page yet. Ask for one in the chat and it will appear here.",
        ));
    };

    let url = servers
        .serve(project_id, &site.root)
        .await
        .map_err(|error| IpcError::InvalidInput(error.to_string()))?;
    // The entry page is named in the URL unless it is `index.html`, which the
    // static server already serves for the directory itself. Without this a
    // project whose page is `cafe-blue.html` served a directory listing.
    let url = if site.entry.is_empty() {
        url
    } else {
        format!("{url}/{}", site.entry)
    };
    Ok(StaticPreview {
        url: Some(url),
        reason: None,
    })
}

/// Stop serving this project. Called when the preview closes, so a project's
/// files are not left reachable after the pane that asked for them is gone.
#[tauri::command]
pub fn stop_preview_server(project_id: i64, servers: State<'_, PreviewServers>) {
    servers.stop(project_id);
}

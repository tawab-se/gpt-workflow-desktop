//! Settings commands. Thin: validate, dispatch, return a typed result.

use tauri::State;

use super::error::IpcError;
use crate::constants::{
    PANEL_TABS, PANEL_WIDTH_MAX, PANEL_WIDTH_MIN, RAIL_WIDTH_MAX, RAIL_WIDTH_MIN,
};
use crate::logging;
use crate::store::logs::Level;
use crate::store::settings::{self, Settings};
use crate::store::Db;

#[tauri::command]
pub fn get_settings(db: State<'_, Db>) -> Result<Settings, IpcError> {
    Ok(db.with(settings::get)?)
}

#[tauri::command]
pub fn update_settings(db: State<'_, Db>, settings: Settings) -> Result<Settings, IpcError> {
    validate(&settings)?;
    db.with(|conn| settings::update(conn, &settings))?;

    // The base URL is recorded; it is configuration, not a credential. The key
    // is never touched here.
    let details = serde_json::json!({
        "providerBaseUrl": settings.provider_base_url,
        "model": settings.model,
    })
    .to_string();
    logging::audit(
        &db,
        Level::Info,
        "settings",
        "provider settings updated",
        Some(&details),
    );

    Ok(settings)
}

#[tauri::command]
pub fn get_launch_count(db: State<'_, Db>) -> Result<i64, IpcError> {
    Ok(db.with(settings::launch_count)?)
}

/// Section 22 forbids handing an arbitrary string to anything that will later
/// open a connection. The base URL becomes an HTTP request in Phase 2, so the
/// scheme is checked at the boundary rather than at the point of use.
///
/// The `ui` group is checked too. It is written by the layout store on every
/// drag, so a bad value would be persisted silently and reappear on the next
/// launch as a broken window.
fn validate(settings: &Settings) -> Result<(), IpcError> {
    let url = settings.provider_base_url.trim();

    if url.is_empty() {
        return Err(IpcError::InvalidInput(
            "The provider base URL cannot be empty.".into(),
        ));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(IpcError::InvalidInput(
            "The provider base URL must start with http:// or https://.".into(),
        ));
    }

    let ui = &settings.ui;
    if !PANEL_TABS.contains(&ui.panel_tab.as_str()) {
        return Err(IpcError::InvalidInput(format!(
            "`{}` is not a side panel tab.",
            ui.panel_tab
        )));
    }
    if !(RAIL_WIDTH_MIN..=RAIL_WIDTH_MAX).contains(&ui.rail_width) {
        return Err(IpcError::InvalidInput(format!(
            "The rail width must be between {RAIL_WIDTH_MIN} and {RAIL_WIDTH_MAX} pixels."
        )));
    }
    if !(PANEL_WIDTH_MIN..=PANEL_WIDTH_MAX).contains(&ui.panel_width) {
        return Err(IpcError::InvalidInput(format!(
            "The side panel width must be between {PANEL_WIDTH_MIN} and {PANEL_WIDTH_MAX} pixels."
        )));
    }
    Ok(())
}

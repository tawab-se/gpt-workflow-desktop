//! Settings commands. Thin: validate, dispatch, return a typed result.

use tauri::State;

use super::error::IpcError;
use crate::constants::{
    CANVAS_WIDTH_MAX, CANVAS_WIDTH_MIN, PANEL_TABS, PANEL_WIDTH_MAX, PANEL_WIDTH_MIN, PROVIDERS,
    RAIL_WIDTH_MAX, RAIL_WIDTH_MIN,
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
        "provider": settings.provider,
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
    if !PROVIDERS.contains(&settings.provider.as_str()) {
        return Err(IpcError::InvalidInput(format!(
            "`{}` is not a supported provider.",
            settings.provider
        )));
    }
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
    if !matches!(
        settings.provider_transport.as_str(),
        "auto" | "responses" | "chat_completions"
    ) {
        return Err(IpcError::InvalidInput(
            "Provider transport must be auto, responses, or chat_completions.".into(),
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
    if !(CANVAS_WIDTH_MIN..=CANVAS_WIDTH_MAX).contains(&ui.canvas_width) {
        return Err(IpcError::InvalidInput(format!(
            "The canvas width must be between {CANVAS_WIDTH_MIN} and {CANVAS_WIDTH_MAX} pixels."
        )));
    }

    // Phase 5 W1: the guards the Runner enforces. Ranges are generous; the
    // point is to refuse nonsense (a negative timeout) at the boundary.
    let g = &settings.guards;
    if !(0..=20).contains(&g.max_repair_attempts) {
        return Err(IpcError::InvalidInput(
            "Maximum repair attempts must be between 0 and 20.".into(),
        ));
    }
    for (name, value) in [
        ("build", g.build_timeout_seconds),
        ("start", g.start_timeout_seconds),
        ("test", g.test_timeout_seconds),
        ("readiness", g.readiness_timeout_seconds),
    ] {
        if !(5..=7200).contains(&value) {
            return Err(IpcError::InvalidInput(format!(
                "The {name} timeout must be between 5 and 7200 seconds."
            )));
        }
    }
    if !(1_000..=100_000).contains(&g.max_excerpt_chars) {
        return Err(IpcError::InvalidInput(
            "The output excerpt ceiling must be between 1,000 and 100,000 characters.".into(),
        ));
    }

    // Phase 6 W9: the discovery guards.
    if !(1..=200).contains(&g.max_context_files) {
        return Err(IpcError::InvalidInput(
            "Maximum context files must be between 1 and 200.".into(),
        ));
    }
    if !(1_000..=200_000).contains(&g.max_context_tokens) {
        return Err(IpcError::InvalidInput(
            "Maximum context tokens must be between 1,000 and 200,000.".into(),
        ));
    }
    if !(0..=20_000).contains(&g.max_map_tokens) {
        return Err(IpcError::InvalidInput(
            "Maximum symbol-map tokens must be between 0 and 20,000.".into(),
        ));
    }
    if !(1..=200).contains(&g.max_search_results) {
        return Err(IpcError::InvalidInput(
            "Maximum search results must be between 1 and 200.".into(),
        ));
    }
    if !(1..=120).contains(&g.discovery_timeout_seconds) {
        return Err(IpcError::InvalidInput(
            "The discovery timeout must be between 1 and 120 seconds.".into(),
        ));
    }

    // Phase 7: budgets and retention.
    if !g.run_budget_usd.is_finite() || !(0.0..=1000.0).contains(&g.run_budget_usd) {
        return Err(IpcError::InvalidInput(
            "The run budget must be between $0 and $1000.".into(),
        ));
    }
    if !g.daily_budget_usd.is_finite() || !(0.0..=10_000.0).contains(&g.daily_budget_usd) {
        return Err(IpcError::InvalidInput(
            "The daily budget must be between $0 and $10,000.".into(),
        ));
    }
    if !(0..=3650).contains(&g.log_retention_days) {
        return Err(IpcError::InvalidInput(
            "Log retention must be between 0 and 3650 days.".into(),
        ));
    }
    for (name, value, min, max) in [
        ("agent rounds", g.max_agent_rounds, 1, 20),
        ("local tool calls", g.max_local_tool_calls, 1, 50),
        ("web search calls", g.max_web_search_calls, 0, 20),
        ("agent tool tokens", g.max_agent_tool_tokens, 1_000, 100_000),
        ("files per tool call", g.max_files_per_tool_call, 1, 10),
        ("proposal verifications", g.max_verify_calls, 0, 5),
        ("verification seconds", g.verify_timeout_seconds, 10, 900),
    ] {
        if !(min..=max).contains(&value) {
            return Err(IpcError::InvalidInput(format!(
                "Maximum {name} must be between {min} and {max}."
            )));
        }
    }
    Ok(())
}

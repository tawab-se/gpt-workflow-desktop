//! Typed round-trip proving the IPC bridge pattern — and the About section's
//! facts (UX change W1): where the data lives and which price table loaded.

use serde::Serialize;
use tauri::State;

use crate::cost::PriceTable;
use crate::platform;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub tauri_version: String,
    /// The DevAssist data directory — database, logs, runs (section 6).
    pub data_dir: String,
    /// Where the price table came from and how many models it prices (§17).
    pub price_table_source: String,
    pub price_table_models: usize,
}

/// The frontend gets a strongly-typed struct, not a loose JSON blob. Every
/// other command follows this shape.
#[tauri::command]
pub fn get_app_info(app: tauri::AppHandle, prices: State<'_, PriceTable>) -> AppInfo {
    let package_info = app.package_info();
    AppInfo {
        name: package_info.name.clone(),
        version: package_info.version.to_string(),
        tauri_version: tauri::VERSION.to_string(),
        data_dir: platform::data_dir(&app)
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        price_table_source: prices.source.clone(),
        price_table_models: prices.len(),
    }
}

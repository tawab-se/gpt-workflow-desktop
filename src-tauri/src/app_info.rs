use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub tauri_version: String,
}

/// Typed round-trip: frontend calls this and gets back a strongly-typed
/// struct (not a loose JSON blob), proving the IPC bridge pattern.
#[tauri::command]
pub fn get_app_info(app: tauri::AppHandle) -> AppInfo {
    use tauri::Manager;
    let package_info = app.package_info();
    AppInfo {
        name: package_info.name.clone(),
        version: package_info.version.to_string(),
        tauri_version: tauri::VERSION.to_string(),
    }
}

//! DevLoop — Tauri entry point and wiring.
//!
//! Layer boundaries are AGENTS.md section 4. Modules arrive with the phase that
//! needs them; `ARCHITECTURE.md` records which is which.

pub mod constants;
pub mod context;
pub mod ipc;
pub mod logging;
pub mod model;
pub mod platform;
pub mod projects;
pub mod secrets;
pub mod store;

use tauri::Manager;

use ipc::inflight::InflightMessages;
use store::logs::Level;
use store::Db;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle().clone();

            let data_dir = platform::data_dir(&handle)?;
            let logs_dir = platform::logs_dir(&handle)?;
            platform::ensure_dir(&data_dir)?;
            platform::ensure_dir(&logs_dir)?;

            // The guard flushes the rolling file writer on drop, so it lives as
            // long as the app does.
            let guard = logging::init(&logs_dir);
            app.manage(guard);

            let db = Db::open(&data_dir.join(constants::DB_FILE_NAME))?;

            // Counted once, here. Doing this in a React effect made it fire
            // twice under StrictMode and race itself.
            let launches = db.with(store::settings::increment_launch_count)?;

            let details = serde_json::json!({
                "launchCount": launches,
                "dataDir": data_dir.display().to_string(),
            })
            .to_string();
            logging::audit(&db, Level::Info, "app", "DevLoop started", Some(&details));

            app.manage(db);
            app.manage(InflightMessages::default());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                if let Some(db) = window.try_state::<Db>() {
                    logging::audit(&db, Level::Info, "app", "DevLoop shutting down", None);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ipc::app_info::get_app_info,
            ipc::settings::get_settings,
            ipc::settings::update_settings,
            ipc::settings::get_launch_count,
            ipc::logs::get_logs,
            ipc::open::open_app_url,
            ipc::secrets::set_api_key,
            ipc::secrets::has_api_key,
            ipc::secrets::clear_api_key,
            ipc::projects::pick_project_folder,
            ipc::projects::list_projects,
            ipc::projects::get_project,
            ipc::projects::create_project,
            ipc::projects::update_project,
            ipc::projects::archive_project,
            ipc::projects::detect_project_commands,
            ipc::projects::inspect_project_folder,
            ipc::projects::get_project_commands,
            ipc::projects::update_project_commands,
            ipc::projects::open_project_folder,
            ipc::chat::list_conversations,
            ipc::chat::get_conversation,
            ipc::chat::create_conversation,
            ipc::chat::archive_conversation,
            ipc::chat::rename_conversation,
            ipc::chat::send_message,
            ipc::chat::cancel_message,
            ipc::chat::preview_context,
            ipc::chat::list_models,
            ipc::chat::get_usage_summary,
            ipc::context::list_project_files,
            ipc::context::list_context_rules,
            ipc::context::add_context_rule,
            ipc::context::remove_context_rule,
            ipc::context::get_context_selection,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

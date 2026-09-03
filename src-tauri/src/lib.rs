//! DevAssist — Tauri entry point and wiring.
//!
//! Layer boundaries are AGENTS.md section 4. Modules arrive with the phase that
//! needs them; `ARCHITECTURE.md` records which is which.

pub mod agent;
pub mod changeset;
pub mod constants;
pub mod context;
pub mod cost;
pub mod exec;
pub mod git;
pub mod ipc;
pub mod logging;
pub mod model;
pub mod platform;
pub mod preview;
pub mod projects;
pub mod runner;
pub mod secrets;
pub mod store;
#[cfg(test)]
pub mod test_support;

use tauri::Manager;

use exec::Processes;
use ipc::inflight::InflightMessages;
use runner::{ActiveRuns, RunControl};
use store::logs::Level;
use store::Db;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // First, before anything opens the database. Two copies of the app
        // share one SQLite file, one keyring entry, and one set of tracked dev
        // servers — the second launch would fight the first for all three.
        // Instead it hands its argument list to the running instance and
        // exits, and the running window comes to the front.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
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

            // Before anything else starts a process: a previous launch that
            // crashed, or was killed, never ran its shutdown hook, and its dev
            // server is still holding a port and memory. Each entry is checked
            // against the start time recorded with it, so a pid the operating
            // system has since handed to something else is skipped rather than
            // killed.
            let servers = data_dir.join(constants::RUNNING_SERVERS_FILE);
            let swept = exec::orphans::sweep(&servers);

            let db = Db::open(&data_dir.join(constants::DB_FILE_NAME))?;

            // Counted once, here. Doing this in a React effect made it fire
            // twice under StrictMode and race itself.
            let launches = db.with(store::settings::increment_launch_count)?;

            let details = serde_json::json!({
                "launchCount": launches,
                "dataDir": data_dir.display().to_string(),
            })
            .to_string();
            logging::audit(&db, Level::Info, "app", "DevAssist started", Some(&details));

            // Phase 5 E10: a `running` run from a previous session is either
            // paused on a repair proposal (left alone) or was interrupted
            // (marked failed, so it holds nothing).
            runner::recover_interrupted(&db);

            if !swept.is_empty() {
                logging::audit(
                    &db,
                    Level::Warn,
                    "exec",
                    "dev servers left running by a previous launch were stopped",
                    Some(&serde_json::json!({ "pids": swept }).to_string()),
                );
            }

            // Section 18: retention, pruned at startup and logged.
            if let Ok(settings) = db.with(store::settings::get) {
                let days = settings.guards.log_retention_days;
                if let Ok(pruned) = db.with(|conn| store::logs::prune_older_than(conn, days)) {
                    if pruned > 0 {
                        logging::audit(
                            &db,
                            Level::Info,
                            "app",
                            "activity log pruned",
                            Some(
                                &serde_json::json!({ "removed": pruned, "retentionDays": days })
                                    .to_string(),
                            ),
                        );
                    }
                }
            }

            // The timeline keeps both file bodies per edit so a change can be
            // walked either way. Once new work is applied over a reverted
            // change it can never be re-applied, so those bodies are dead
            // weight — cleared here rather than growing without bound.
            if let Ok(cleared) = db.with(store::changesets::prune_unreachable_bodies) {
                if cleared > 0 {
                    logging::audit(
                        &db,
                        Level::Info,
                        "app",
                        "unreachable timeline bodies cleared",
                        Some(&serde_json::json!({ "edits": cleared }).to_string()),
                    );
                }
            }

            // Section 17: the price table, data not code.
            let prices = cost::PriceTable::load(&handle);
            logging::audit(
                &db,
                if prices.is_empty() {
                    Level::Warn
                } else {
                    Level::Info
                },
                "cost",
                "price table loaded",
                Some(
                    &serde_json::json!({ "models": prices.len(), "source": prices.source })
                        .to_string(),
                ),
            );

            // `log:appended` needs a handle; from here on every audit row
            // reaches the Logs tab live.
            logging::attach(handle.clone());

            app.manage(db);
            app.manage(prices);
            app.manage(InflightMessages::default());
            app.manage(agent::user_input::UserInputRequests::default());
            app.manage(ActiveRuns::default());
            app.manage(RunControl::default());
            let processes = Processes::default();
            // From here on, every dev server this launch starts or stops is
            // written down, so the next launch can finish the job if this one
            // does not get the chance.
            processes.record_at(servers);
            app.manage(processes);
            app.manage(preview::PreviewServers::default());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                // Section 12: closing the app kills all tracked processes.
                if let Some(processes) = window.try_state::<Processes>() {
                    let killed = processes.kill_all();
                    if let Some(db) = window.try_state::<Db>() {
                        if !killed.is_empty() {
                            logging::audit(
                                &db,
                                Level::Info,
                                "exec",
                                "processes killed at shutdown",
                                Some(&serde_json::json!({ "pids": killed }).to_string()),
                            );
                        }
                    }
                }
                if let Some(db) = window.try_state::<Db>() {
                    logging::audit(&db, Level::Info, "app", "DevAssist shutting down", None);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ipc::app_info::get_app_info,
            ipc::settings::get_settings,
            ipc::settings::update_settings,
            ipc::settings::get_launch_count,
            ipc::logs::get_logs,
            ipc::logs::export_logs,
            ipc::open::open_app_url,
            ipc::open::check_app_url,
            ipc::open::check_app_framing,
            ipc::preview::start_preview_server,
            ipc::preview::stop_preview_server,
            ipc::start::project_start_plan,
            ipc::start::start_project,
            ipc::start::stop_project,
            ipc::secrets::set_api_key,
            ipc::secrets::has_api_key,
            ipc::secrets::clear_api_key,
            ipc::projects::pick_project_folder,
            ipc::projects::list_projects,
            ipc::projects::list_archived_projects,
            ipc::projects::restore_project,
            ipc::projects::get_project,
            ipc::projects::create_project,
            ipc::projects::update_project,
            ipc::projects::archive_project,
            ipc::projects::init_project_git,
            ipc::projects::detect_project_commands,
            ipc::projects::inspect_project_folder,
            ipc::projects::get_project_commands,
            ipc::projects::update_project_commands,
            ipc::projects::open_project_folder,
            ipc::chat::list_conversations,
            ipc::chat::list_archived_conversations,
            ipc::chat::get_conversation,
            ipc::chat::create_conversation,
            ipc::chat::archive_conversation,
            ipc::chat::delete_conversation,
            ipc::chat::restore_conversation,
            ipc::chat::rename_conversation,
            ipc::chat::send_message,
            ipc::chat::cancel_message,
            ipc::chat::respond_to_agent_input,
            ipc::chat::cancel_agent_input,
            ipc::chat::preview_context,
            ipc::chat::list_models,
            ipc::chat::get_usage_summary,
            ipc::chat::get_project_usage,
            ipc::chat::get_usage_by_model,
            ipc::chat::get_message,
            ipc::attachments::pick_image_file,
            ipc::attachments::read_image_file_by_path,
            ipc::attachments::list_message_attachments,
            ipc::attachments::get_attachment_data,
            ipc::chat::get_agent_tool_calls,
            ipc::changesets::get_changeset,
            ipc::changesets::get_changeset_diff,
            ipc::changesets::changeset_missing_dependencies,
            ipc::changesets::reject_changeset,
            ipc::changesets::apply_changeset,
            ipc::changesets::get_run,
            ipc::changesets::revert_run,
            ipc::changesets::project_timeline,
            ipc::changesets::revert_to_position,
            ipc::changesets::reapply_changeset,
            ipc::changesets::list_runs,
            ipc::changesets::cancel_run,
            ipc::open::open_path,
            ipc::open::open_log_file,
            ipc::context::list_project_files,
            ipc::context::list_context_rules,
            ipc::context::add_context_rule,
            ipc::context::remove_context_rule,
            ipc::context::get_context_selection,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

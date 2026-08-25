//! Structured logging.
//!
//! Two sinks, for two audiences. `tracing` goes to stdout (visible in
//! `tauri dev`) and to a rolling file, and is for whoever is debugging the
//! app. The `logs` table is the user's audit trail from AGENTS.md section 18,
//! surfaced in the Logs tab.
//!
//! `audit` writes both, so an event cannot appear in one and be missing from
//! the other.

use std::path::Path;
use std::sync::OnceLock;

use tauri::{AppHandle, Emitter};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

use crate::store::logs::{self, Level, NewLog};
use crate::store::Db;

/// Set once at startup so `audit` can emit `log:appended` (section 19;
/// Phase 7 G8's live tail) without every caller threading an `AppHandle`.
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn attach(app: AppHandle) {
    let _ = APP.set(app);
}

/// Initialise the subscriber.
///
/// The returned guard flushes the file writer on drop and must be kept alive
/// for the life of the process.
pub fn init(logs_dir: &Path) -> WorkerGuard {
    let file_appender = tracing_appender::rolling::daily(logs_dir, "devloop.log");
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,devloop_lib=debug"));

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_target(true))
        .with(fmt::layer().with_ansi(false).with_writer(file_writer))
        .init();

    guard
}

/// Record a user-visible event in both sinks.
///
/// Never returns an error. A failure to write the audit row is itself logged,
/// because losing an audit entry must not take down the operation that
/// produced it.
pub fn audit(db: &Db, level: Level, scope: &str, message: &str, data_json: Option<&str>) {
    match level {
        Level::Debug => tracing::debug!(scope, "{message}"),
        Level::Info => tracing::info!(scope, "{message}"),
        Level::Warn => tracing::warn!(scope, "{message}"),
        Level::Error => tracing::error!(scope, "{message}"),
    }

    let entry = NewLog {
        data_json,
        ..NewLog::new(level, scope, message)
    };

    match db.with(|conn| logs::append(conn, &entry)) {
        Ok(id) => {
            if let Some(app) = APP.get() {
                app.emit(
                    "log:appended",
                    &serde_json::json!({ "id": id, "level": level }),
                )
                .ok();
            }
        }
        Err(e) => tracing::error!(error = %e, "could not write the activity log row"),
    }
}

//! OS-touching path resolution, behind a single boundary (PLAN decision 10).
//!
//! AGENTS.md section 6 names `%APPDATA%/DevAssist/devloop.db` as the delivery
//! target. Resolving through the OS data directory yields exactly that on
//! Windows and `~/.local/share/DevAssist` on the Linux development machine.
//! Neither path is hardcoded.
//!
//! Phase 0 does not build Exec — section 12 is Phase 5. Only paths and the
//! default-shell constant are platform-aware here.

use std::path::PathBuf;

use tauri::{AppHandle, Manager, Runtime};

use crate::constants::APP_DIR_NAME;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("could not resolve the OS data directory: {0}")]
    DataDir(#[from] tauri::Error),

    #[error("could not create {path}: {source}")]
    CreateDir {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// `%APPDATA%/DevAssist` on Windows, `~/.local/share/DevAssist` on Linux.
pub fn data_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, PlatformError> {
    Ok(app.path().data_dir()?.join(APP_DIR_NAME))
}

/// Rolling `tracing` log files live here. Distinct from the `logs` table,
/// which is the user-facing activity log of section 18.
pub fn logs_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, PlatformError> {
    Ok(data_dir(app)?.join("logs"))
}

/// Full per-run command output and non-Git checkpoint snapshots (sections 11
/// and 13). Created here so Phase 4 and Phase 5 inherit the boundary.
pub fn runs_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, PlatformError> {
    Ok(data_dir(app)?.join("runs"))
}

pub fn ensure_dir(path: &std::path::Path) -> Result<(), PlatformError> {
    std::fs::create_dir_all(path).map_err(|source| PlatformError::CreateDir {
        path: path.display().to_string(),
        source,
    })
}

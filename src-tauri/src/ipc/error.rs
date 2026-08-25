//! The single error type crossing the IPC boundary.
//!
//! AGENTS.md section 19: "Errors carry a machine-readable code and a
//! human-readable message; the UI shows the message and logs the code."
//! The scaffold serialised errors to a bare string, which lost the code.

use serde::{Serialize, Serializer};

use crate::changeset::ChangesetError;
use crate::git::RevertError;
use crate::model::ModelError;
use crate::platform::PlatformError;
use crate::runner::RunnerError;
use crate::secrets::SecretError;
use crate::store::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("{0}")]
    Store(#[from] StoreError),

    #[error("{0}")]
    Secrets(#[from] SecretError),

    #[error("{0}")]
    Platform(#[from] PlatformError),

    #[error("{0}")]
    Opener(#[from] tauri_plugin_opener::Error),

    #[error("{0}")]
    Model(#[from] ModelError),

    #[error("{0}")]
    InvalidInput(String),

    #[error("{0} was not found")]
    NotFound(String),

    #[error("{0}")]
    PathRejected(String),

    /// W3: "refuses a `pin` that the denylist matches, with code `denylisted`
    /// and the pattern in the message." A dedicated variant rather than
    /// `InvalidInput`, because the phase file names this exact code.
    #[error("{0}")]
    Denylisted(String),

    /// Phase 3: a stored changeset could not be rebuilt or parsed.
    #[error("{0}")]
    Changeset(#[from] ChangesetError),

    /// Phase 3: `apply_changeset` refused or failed to start a run. The
    /// code comes from the Runner's own variant.
    #[error("{0}")]
    Runner(#[from] RunnerError),

    /// A transition the changeset's current status does not allow
    /// (rejecting an applied changeset, for example).
    #[error("{0}")]
    InvalidState(String),

    /// Phase 4: the working tree could not be restored to the checkpoint.
    #[error("{0}")]
    Revert(#[from] RevertError),

    /// Phase 7: a send or run was refused before dispatch because it would
    /// pass a budget ceiling (section 14).
    #[error("{0}")]
    BudgetExceeded(String),
}

impl IpcError {
    /// Stable identifier for the UI to branch on and for logs to record.
    /// Changing one of these is a breaking change to the frontend.
    pub fn code(&self) -> &'static str {
        match self {
            IpcError::Store(_) => "store_error",
            IpcError::Secrets(_) => "credential_store_error",
            IpcError::Platform(_) => "platform_error",
            IpcError::Opener(_) => "opener_error",
            IpcError::Model(_) => "model_error",
            IpcError::InvalidInput(_) => "invalid_input",
            IpcError::NotFound(_) => "not_found",
            IpcError::PathRejected(_) => "path_rejected",
            IpcError::Denylisted(_) => "denylisted",
            IpcError::Changeset(_) => "changeset_invalid",
            IpcError::Runner(err) => err.code(),
            IpcError::InvalidState(_) => "invalid_state",
            IpcError::Revert(_) => "revert_failed",
            IpcError::BudgetExceeded(_) => "budget_exceeded",
        }
    }
}

impl Serialize for IpcError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("IpcError", 2)?;
        s.serialize_field("code", self.code())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}

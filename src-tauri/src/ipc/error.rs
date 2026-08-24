//! The single error type crossing the IPC boundary.
//!
//! AGENTS.md section 19: "Errors carry a machine-readable code and a
//! human-readable message; the UI shows the message and logs the code."
//! The scaffold serialised errors to a bare string, which lost the code.

use serde::{Serialize, Serializer};

use crate::platform::PlatformError;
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
    InvalidInput(String),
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
            IpcError::InvalidInput(_) => "invalid_input",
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

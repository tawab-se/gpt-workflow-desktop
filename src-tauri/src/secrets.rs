use keyring::Entry;
use thiserror::Error;

const SERVICE: &str = "com.tawab.gptworkflowdesktop";
const API_KEY_ACCOUNT: &str = "openai_api_key";

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("keyring error: {0}")]
    Keyring(#[from] keyring::Error),
}

impl serde::Serialize for SecretError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

fn entry() -> Result<Entry, SecretError> {
    Ok(Entry::new(SERVICE, API_KEY_ACCOUNT)?)
}

/// Stores the API key in the OS credential store (Windows Credential Manager,
/// macOS Keychain, or Linux Secret Service depending on platform).
/// The key value is never returned to the frontend.
#[tauri::command]
pub fn set_api_key(key: String) -> Result<(), SecretError> {
    entry()?.set_password(&key)?;
    Ok(())
}

/// Returns whether an API key is currently stored, without exposing the value.
#[tauri::command]
pub fn has_api_key() -> Result<bool, SecretError> {
    match entry()?.get_password() {
        Ok(_) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Removes the API key from the OS credential store.
#[tauri::command]
pub fn clear_api_key() -> Result<(), SecretError> {
    match entry()?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

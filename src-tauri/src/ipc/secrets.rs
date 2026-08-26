//! API key commands.
//!
//! Sections 21 and 22: there is deliberately no `get_api_key`. The value moves
//! from the frontend into the credential store and never comes back.

use tauri::State;

use super::error::IpcError;
use crate::constants::PROVIDERS;
use crate::logging;
use crate::secrets;
use crate::store::logs::Level;
use crate::store::Db;

fn account(provider: &str) -> Result<&str, IpcError> {
    PROVIDERS
        .contains(&provider)
        .then_some(provider)
        .ok_or_else(|| IpcError::InvalidInput(format!("`{provider}` is not a supported provider.")))
}

fn account_details(provider: &str) -> String {
    serde_json::json!({ "account": provider }).to_string()
}

#[tauri::command]
pub fn set_api_key(db: State<'_, Db>, provider: String, key: String) -> Result<(), IpcError> {
    let provider = account(&provider)?;
    let key = key.trim();
    if key.is_empty() {
        return Err(IpcError::InvalidInput(
            "The API key cannot be empty.".into(),
        ));
    }

    secrets::set_api_key(provider, key)?;

    // The event is logged. The value is not, and could not be even by accident:
    // `store::logs::append` redacts every registered secret on the way in.
    logging::audit(
        &db,
        Level::Info,
        "secrets",
        "API key stored in the OS credential store",
        Some(&account_details(provider)),
    );
    Ok(())
}

#[tauri::command]
pub fn has_api_key(provider: String) -> Result<bool, IpcError> {
    Ok(secrets::has_api_key(account(&provider)?)?)
}

#[tauri::command]
pub fn clear_api_key(db: State<'_, Db>, provider: String) -> Result<(), IpcError> {
    let provider = account(&provider)?;
    secrets::clear_api_key(provider)?;
    logging::audit(
        &db,
        Level::Info,
        "secrets",
        "API key cleared from the OS credential store",
        Some(&account_details(provider)),
    );
    Ok(())
}

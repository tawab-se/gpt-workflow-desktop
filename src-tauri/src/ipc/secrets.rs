//! API key commands.
//!
//! Sections 21 and 22: there is deliberately no `get_api_key`. The value moves
//! from the frontend into the credential store and never comes back.

use tauri::State;

use super::error::IpcError;
use crate::constants::DEFAULT_PROVIDER_ACCOUNT;
use crate::logging;
use crate::secrets;
use crate::store::logs::Level;
use crate::store::Db;

fn account_details() -> String {
    serde_json::json!({ "account": DEFAULT_PROVIDER_ACCOUNT }).to_string()
}

#[tauri::command]
pub fn set_api_key(db: State<'_, Db>, key: String) -> Result<(), IpcError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(IpcError::InvalidInput(
            "The API key cannot be empty.".into(),
        ));
    }

    secrets::set_api_key(DEFAULT_PROVIDER_ACCOUNT, key)?;

    // The event is logged. The value is not, and could not be even by accident:
    // `store::logs::append` redacts every registered secret on the way in.
    logging::audit(
        &db,
        Level::Info,
        "secrets",
        "API key stored in the OS credential store",
        Some(&account_details()),
    );
    Ok(())
}

#[tauri::command]
pub fn has_api_key() -> Result<bool, IpcError> {
    Ok(secrets::has_api_key(DEFAULT_PROVIDER_ACCOUNT)?)
}

#[tauri::command]
pub fn clear_api_key(db: State<'_, Db>) -> Result<(), IpcError> {
    secrets::clear_api_key(DEFAULT_PROVIDER_ACCOUNT)?;
    logging::audit(
        &db,
        Level::Info,
        "secrets",
        "API key cleared from the OS credential store",
        Some(&account_details()),
    );
    Ok(())
}

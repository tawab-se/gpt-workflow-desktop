//! Image attachment commands. AGENTS.md section 19.
//!
//! The file picker runs in Rust via `tauri-plugin-dialog`, the same pattern
//! as `projects::pick_project_folder` — the webview is granted nothing new.

use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use super::error::IpcError;
use crate::constants::MAX_ATTACHMENT_BYTES;
use crate::store::attachments;
use crate::store::Db;

fn mime_type_for_extension(path: &std::path::Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        _ => None,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedImage {
    pub file_name: String,
    pub mime_type: String,
    pub data_base64: String,
    pub byte_size: usize,
}

/// Reads and base64-encodes an image already sitting on disk — shared by
/// the file picker and by pasting a path that names one, so both produce
/// the exact same shape the composer turns into a thumbnail chip.
fn read_image_from_path(file_path: &std::path::Path) -> Result<PickedImage, IpcError> {
    let Some(mime_type) = mime_type_for_extension(file_path) else {
        return Err(IpcError::InvalidInput(
            "That file type isn't a supported image.".into(),
        ));
    };

    let data = std::fs::read(file_path)
        .map_err(|e| IpcError::InvalidInput(format!("Could not read the selected file: {e}")))?;
    if data.len() > MAX_ATTACHMENT_BYTES {
        return Err(IpcError::InvalidInput(format!(
            "Images must be under {} MB.",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }

    let file_name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".to_owned());

    Ok(PickedImage {
        file_name,
        mime_type: mime_type.to_owned(),
        byte_size: data.len(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(data),
    })
}

/// Opens the OS file picker filtered to image types, reads the chosen file,
/// and returns it base64-encoded — one round trip instead of a pick then a
/// separate read, since the composer needs the bytes immediately to build a
/// thumbnail and attach it to the draft.
///
/// Returns `None` when the user cancels; that is not an error.
#[tauri::command]
pub async fn pick_image_file(app: AppHandle) -> Result<Option<PickedImage>, IpcError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
        .pick_file(move |path| {
            let _ = tx.send(path);
        });

    let picked = rx
        .await
        .map_err(|_| IpcError::InvalidInput("the image picker closed without a response".into()))?;

    let Some(file_path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };

    read_image_from_path(&file_path).map(Some)
}

/// Some screenshot tools (notably several Linux ones) put the saved file's
/// path on the clipboard as text rather than the image bytes themselves —
/// pasting then looks like typing a path, not attaching an image. The
/// composer calls this when a paste is plain text that looks like an image
/// path, so it can still end up attached the normal way instead of landing
/// as literal text in the message. Only ever reads a path the user's own
/// clipboard already names — never a path constructed from a message or any
/// other untrusted source.
///
/// Returns `None` for anything that isn't a real, readable image file at
/// that exact path — the caller falls back to treating the paste as plain
/// text rather than surfacing a read error for what could just be an
/// ordinary line of text that happens to look path-like.
#[tauri::command]
pub fn read_image_file_by_path(path: String) -> Result<Option<PickedImage>, IpcError> {
    let file_path = std::path::Path::new(&path);
    if !file_path.is_absolute() || !file_path.is_file() {
        return Ok(None);
    }
    match read_image_from_path(file_path) {
        Ok(image) => Ok(Some(image)),
        Err(_) => Ok(None),
    }
}

#[tauri::command]
pub fn list_message_attachments(
    db: State<'_, Db>,
    message_id: i64,
) -> Result<Vec<attachments::AttachmentMeta>, IpcError> {
    Ok(db.with(|conn| attachments::list_for_message(conn, message_id))?)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentData {
    pub mime_type: String,
    pub data_base64: String,
}

/// Fetches one attachment's bytes for a thumbnail — never sent unasked, and
/// never as part of a bare message row (§22: a blob crosses IPC only when a
/// caller names its id).
#[tauri::command]
pub fn get_attachment_data(
    db: State<'_, Db>,
    attachment_id: i64,
) -> Result<Option<AttachmentData>, IpcError> {
    let found = db.with(|conn| attachments::get_data(conn, attachment_id))?;
    Ok(found.map(|a| AttachmentData {
        mime_type: a.mime_type,
        data_base64: base64::engine::general_purpose::STANDARD.encode(a.data),
    }))
}

//! Typed settings access.
//!
//! The table underneath is key/value, but that shape stops at this module's
//! boundary. Callers get a `Settings` struct, so a typo in a key name is a
//! compile error rather than a silently missing value.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::constants::{
    DEFAULT_PROVIDER_BASE_URL, PANEL_TABS, PANEL_WIDTH_DEFAULT, RAIL_WIDTH_DEFAULT,
};

const KEY_PROVIDER_BASE_URL: &str = "provider_base_url";
const KEY_MODEL: &str = "model";
const KEY_LAUNCH_COUNT: &str = "launch_count";
const KEY_ACTIVE_PROJECT_ID: &str = "active_project_id";
const KEY_UI_RAIL_COLLAPSED: &str = "ui_rail_collapsed";
const KEY_UI_PANEL_OPEN: &str = "ui_panel_open";
const KEY_UI_PANEL_TAB: &str = "ui_panel_tab";
const KEY_UI_RAIL_WIDTH: &str = "ui_rail_width";
const KEY_UI_PANEL_WIDTH: &str = "ui_panel_width";

/// User-facing settings that survive a restart.
///
/// The section 14 guards are not here. Phase 0 keeps them as constants; the
/// Limits tab that makes them editable is Phase 7 (PLAN decision 12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub provider_base_url: String,
    /// Section 16 forbids hardcoding a model name, so this starts empty and the
    /// user supplies it. Phase 2 replaces free text with a fetched list.
    pub model: String,
    /// Phase 1 (W5): which project the app reopens to. `None` until a project
    /// has been registered and selected at least once.
    pub active_project_id: Option<i64>,
    pub ui: UiSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider_base_url: DEFAULT_PROVIDER_BASE_URL.to_owned(),
            model: String::new(),
            active_project_id: None,
            ui: UiSettings::default(),
        }
    }
}

/// Chrome state that survives a restart: which columns are showing, how wide
/// they are, and which panel tab was last open.
///
/// Section 6 makes SQLite the source of truth for anything surviving a
/// restart, so this is stored as ordinary settings rows rather than in
/// `localStorage`. Each field is its own row, keyed `ui_*`, so a later phase
/// can add one without a migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSettings {
    pub rail_collapsed: bool,
    pub panel_open: bool,
    pub panel_tab: String,
    pub rail_width: i64,
    pub panel_width: i64,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            rail_collapsed: false,
            panel_open: true,
            panel_tab: PANEL_TABS[0].to_owned(),
            rail_width: RAIL_WIDTH_DEFAULT,
            panel_width: PANEL_WIDTH_DEFAULT,
        }
    }
}

pub fn get(conn: &Connection) -> Result<Settings, StoreError> {
    let defaults = Settings::default();
    Ok(Settings {
        provider_base_url: read(conn, KEY_PROVIDER_BASE_URL)?.unwrap_or(defaults.provider_base_url),
        model: read(conn, KEY_MODEL)?.unwrap_or(defaults.model),
        active_project_id: read_i64(conn, KEY_ACTIVE_PROJECT_ID)?,
        ui: UiSettings {
            rail_collapsed: read_bool(conn, KEY_UI_RAIL_COLLAPSED)?
                .unwrap_or(defaults.ui.rail_collapsed),
            panel_open: read_bool(conn, KEY_UI_PANEL_OPEN)?.unwrap_or(defaults.ui.panel_open),
            panel_tab: read(conn, KEY_UI_PANEL_TAB)?.unwrap_or(defaults.ui.panel_tab),
            rail_width: read_i64(conn, KEY_UI_RAIL_WIDTH)?.unwrap_or(defaults.ui.rail_width),
            panel_width: read_i64(conn, KEY_UI_PANEL_WIDTH)?.unwrap_or(defaults.ui.panel_width),
        },
    })
}

pub fn update(conn: &Connection, settings: &Settings) -> Result<(), StoreError> {
    write(conn, KEY_PROVIDER_BASE_URL, &settings.provider_base_url)?;
    write(conn, KEY_MODEL, &settings.model)?;

    match settings.active_project_id {
        Some(id) => write(conn, KEY_ACTIVE_PROJECT_ID, &id.to_string())?,
        None => delete(conn, KEY_ACTIVE_PROJECT_ID)?,
    }

    let ui = &settings.ui;
    write(conn, KEY_UI_RAIL_COLLAPSED, bool_to_str(ui.rail_collapsed))?;
    write(conn, KEY_UI_PANEL_OPEN, bool_to_str(ui.panel_open))?;
    write(conn, KEY_UI_PANEL_TAB, &ui.panel_tab)?;
    write(conn, KEY_UI_RAIL_WIDTH, &ui.rail_width.to_string())?;
    write(conn, KEY_UI_PANEL_WIDTH, &ui.panel_width.to_string())
}

/// Increment and return the launch count.
///
/// This runs once in Rust at startup rather than in a React effect. Under
/// StrictMode an effect fires twice in development and two read-modify-writes
/// race the same row, which made the counter unreliable in the scaffold.
pub fn increment_launch_count(conn: &Connection) -> Result<i64, StoreError> {
    let next = launch_count(conn)? + 1;
    write(conn, KEY_LAUNCH_COUNT, &next.to_string())?;
    Ok(next)
}

pub fn launch_count(conn: &Connection) -> Result<i64, StoreError> {
    match read(conn, KEY_LAUNCH_COUNT)? {
        None => Ok(0),
        Some(raw) => raw
            .parse::<i64>()
            .map_err(|_| StoreError::MalformedSetting {
                key: KEY_LAUNCH_COUNT.to_owned(),
                value: raw,
            }),
    }
}

/// Stored as the literal strings `true` and `false`; anything else is a
/// corrupt row rather than something to guess at.
fn read_bool(conn: &Connection, key: &str) -> Result<Option<bool>, StoreError> {
    match read(conn, key)? {
        None => Ok(None),
        Some(raw) => match raw.as_str() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            _ => Err(StoreError::MalformedSetting {
                key: key.to_owned(),
                value: raw,
            }),
        },
    }
}

fn read_i64(conn: &Connection, key: &str) -> Result<Option<i64>, StoreError> {
    match read(conn, key)? {
        None => Ok(None),
        Some(raw) => raw
            .parse::<i64>()
            .map(Some)
            .map_err(|_| StoreError::MalformedSetting {
                key: key.to_owned(),
                value: raw,
            }),
    }
}

fn bool_to_str(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

fn read(conn: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

fn write(conn: &Connection, key: &str, value: &str) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

fn delete(conn: &Connection, key: &str) -> Result<(), StoreError> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

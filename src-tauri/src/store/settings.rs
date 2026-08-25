//! Typed settings access.
//!
//! The table underneath is key/value, but that shape stops at this module's
//! boundary. Callers get a `Settings` struct, so a typo in a key name is a
//! compile error rather than a silently missing value.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::constants::{
    BUILD_TIMEOUT_SECONDS, DAILY_BUDGET_USD, DEFAULT_PROVIDER_BASE_URL, DISCOVERY_TIMEOUT_SECONDS,
    LOG_RETENTION_DAYS, MAX_CONTEXT_FILES, MAX_CONTEXT_TOKENS, MAX_EXCERPT_CHARS, MAX_MAP_TOKENS,
    MAX_REPAIR_ATTEMPTS, MAX_SEARCH_RESULTS, PANEL_TABS, PANEL_WIDTH_DEFAULT, RAIL_WIDTH_DEFAULT,
    READINESS_TIMEOUT_SECONDS, RUN_BUDGET_USD, START_TIMEOUT_SECONDS, TEST_TIMEOUT_SECONDS,
};

const KEY_PROVIDER_BASE_URL: &str = "provider_base_url";
const KEY_MODEL: &str = "model";
const KEY_LAUNCH_COUNT: &str = "launch_count";
const KEY_ACTIVE_PROJECT_ID: &str = "active_project_id";
const KEY_BUDGET_WARNING_DAY: &str = "budget_warning_day";
const KEY_UI_RAIL_COLLAPSED: &str = "ui_rail_collapsed";
const KEY_UI_PANEL_OPEN: &str = "ui_panel_open";
const KEY_UI_PANEL_TAB: &str = "ui_panel_tab";
const KEY_UI_RAIL_WIDTH: &str = "ui_rail_width";
const KEY_UI_PANEL_WIDTH: &str = "ui_panel_width";
const KEY_GUARD_MAX_REPAIR_ATTEMPTS: &str = "guard_max_repair_attempts";
const KEY_GUARD_CONFIRM_EACH_REPAIR: &str = "guard_confirm_each_repair";
const KEY_GUARD_STOP_ON_REPEATED_ERROR: &str = "guard_stop_on_repeated_error";
const KEY_GUARD_RUN_BUDGET_USD: &str = "guard_run_budget_usd";
const KEY_GUARD_DAILY_BUDGET_USD: &str = "guard_daily_budget_usd";
const KEY_GUARD_BUILD_TIMEOUT: &str = "guard_build_timeout_seconds";
const KEY_GUARD_START_TIMEOUT: &str = "guard_start_timeout_seconds";
const KEY_GUARD_TEST_TIMEOUT: &str = "guard_test_timeout_seconds";
const KEY_GUARD_READINESS_TIMEOUT: &str = "guard_readiness_timeout_seconds";
const KEY_GUARD_MAX_EXCERPT_CHARS: &str = "guard_max_excerpt_chars";
const KEY_GUARD_MAX_CONTEXT_FILES: &str = "guard_max_context_files";
const KEY_GUARD_MAX_CONTEXT_TOKENS: &str = "guard_max_context_tokens";
const KEY_GUARD_MAX_MAP_TOKENS: &str = "guard_max_map_tokens";
const KEY_GUARD_MAX_SEARCH_RESULTS: &str = "guard_max_search_results";
const KEY_GUARD_DISCOVERY_TIMEOUT: &str = "guard_discovery_timeout_seconds";
const KEY_GUARD_LOG_RETENTION_DAYS: &str = "guard_log_retention_days";

/// User-facing settings that survive a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Section 14 guards the Runner, Context, and Cost layers read (Phases
    /// 5–7). The constants are the defaults; the Limits tab edits these.
    pub guards: GuardSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider_base_url: DEFAULT_PROVIDER_BASE_URL.to_owned(),
            model: String::new(),
            active_project_id: None,
            ui: UiSettings::default(),
            guards: GuardSettings::default(),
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

/// All thirteen section 14 guards, the two section 20 Basic-tier toggles
/// (Phase 5 E9, E10), and the log retention (section 18). Every value is
/// read from the `settings` table when a run starts or a message is sent;
/// the constants only seed the rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardSettings {
    /// 0 is valid: "apply, run the pipeline, never repair" (section 14).
    pub max_repair_attempts: i64,
    pub confirm_each_repair: bool,
    pub stop_on_repeated_error: bool,
    pub run_budget_usd: f64,
    pub daily_budget_usd: f64,
    pub build_timeout_seconds: i64,
    pub start_timeout_seconds: i64,
    pub test_timeout_seconds: i64,
    pub readiness_timeout_seconds: i64,
    pub max_excerpt_chars: i64,
    pub max_context_files: i64,
    pub max_context_tokens: i64,
    pub max_map_tokens: i64,
    pub max_search_results: i64,
    pub discovery_timeout_seconds: i64,
    pub log_retention_days: i64,
}

impl Default for GuardSettings {
    fn default() -> Self {
        Self {
            max_repair_attempts: i64::from(MAX_REPAIR_ATTEMPTS),
            confirm_each_repair: false,
            stop_on_repeated_error: true,
            run_budget_usd: RUN_BUDGET_USD,
            daily_budget_usd: DAILY_BUDGET_USD,
            build_timeout_seconds: BUILD_TIMEOUT_SECONDS as i64,
            start_timeout_seconds: START_TIMEOUT_SECONDS as i64,
            test_timeout_seconds: TEST_TIMEOUT_SECONDS as i64,
            readiness_timeout_seconds: READINESS_TIMEOUT_SECONDS as i64,
            max_excerpt_chars: MAX_EXCERPT_CHARS as i64,
            max_context_files: MAX_CONTEXT_FILES as i64,
            max_context_tokens: MAX_CONTEXT_TOKENS as i64,
            max_map_tokens: MAX_MAP_TOKENS as i64,
            max_search_results: MAX_SEARCH_RESULTS as i64,
            discovery_timeout_seconds: DISCOVERY_TIMEOUT_SECONDS as i64,
            log_retention_days: LOG_RETENTION_DAYS,
        }
    }
}

pub fn get(conn: &Connection) -> Result<Settings, StoreError> {
    let defaults = Settings::default();
    let g = &defaults.guards;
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
        guards: GuardSettings {
            max_repair_attempts: read_i64(conn, KEY_GUARD_MAX_REPAIR_ATTEMPTS)?
                .unwrap_or(g.max_repair_attempts),
            confirm_each_repair: read_bool(conn, KEY_GUARD_CONFIRM_EACH_REPAIR)?
                .unwrap_or(g.confirm_each_repair),
            stop_on_repeated_error: read_bool(conn, KEY_GUARD_STOP_ON_REPEATED_ERROR)?
                .unwrap_or(g.stop_on_repeated_error),
            run_budget_usd: read_f64(conn, KEY_GUARD_RUN_BUDGET_USD)?.unwrap_or(g.run_budget_usd),
            daily_budget_usd: read_f64(conn, KEY_GUARD_DAILY_BUDGET_USD)?
                .unwrap_or(g.daily_budget_usd),
            build_timeout_seconds: read_i64(conn, KEY_GUARD_BUILD_TIMEOUT)?
                .unwrap_or(g.build_timeout_seconds),
            start_timeout_seconds: read_i64(conn, KEY_GUARD_START_TIMEOUT)?
                .unwrap_or(g.start_timeout_seconds),
            test_timeout_seconds: read_i64(conn, KEY_GUARD_TEST_TIMEOUT)?
                .unwrap_or(g.test_timeout_seconds),
            readiness_timeout_seconds: read_i64(conn, KEY_GUARD_READINESS_TIMEOUT)?
                .unwrap_or(g.readiness_timeout_seconds),
            max_excerpt_chars: read_i64(conn, KEY_GUARD_MAX_EXCERPT_CHARS)?
                .unwrap_or(g.max_excerpt_chars),
            max_context_files: read_i64(conn, KEY_GUARD_MAX_CONTEXT_FILES)?
                .unwrap_or(g.max_context_files),
            max_context_tokens: read_i64(conn, KEY_GUARD_MAX_CONTEXT_TOKENS)?
                .unwrap_or(g.max_context_tokens),
            max_map_tokens: read_i64(conn, KEY_GUARD_MAX_MAP_TOKENS)?.unwrap_or(g.max_map_tokens),
            max_search_results: read_i64(conn, KEY_GUARD_MAX_SEARCH_RESULTS)?
                .unwrap_or(g.max_search_results),
            discovery_timeout_seconds: read_i64(conn, KEY_GUARD_DISCOVERY_TIMEOUT)?
                .unwrap_or(g.discovery_timeout_seconds),
            log_retention_days: read_i64(conn, KEY_GUARD_LOG_RETENTION_DAYS)?
                .unwrap_or(g.log_retention_days),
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
    write(conn, KEY_UI_PANEL_WIDTH, &ui.panel_width.to_string())?;

    let g = &settings.guards;
    write(
        conn,
        KEY_GUARD_MAX_REPAIR_ATTEMPTS,
        &g.max_repair_attempts.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_CONFIRM_EACH_REPAIR,
        bool_to_str(g.confirm_each_repair),
    )?;
    write(
        conn,
        KEY_GUARD_STOP_ON_REPEATED_ERROR,
        bool_to_str(g.stop_on_repeated_error),
    )?;
    write(
        conn,
        KEY_GUARD_RUN_BUDGET_USD,
        &g.run_budget_usd.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_DAILY_BUDGET_USD,
        &g.daily_budget_usd.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_BUILD_TIMEOUT,
        &g.build_timeout_seconds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_START_TIMEOUT,
        &g.start_timeout_seconds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_TEST_TIMEOUT,
        &g.test_timeout_seconds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_READINESS_TIMEOUT,
        &g.readiness_timeout_seconds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_EXCERPT_CHARS,
        &g.max_excerpt_chars.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_CONTEXT_FILES,
        &g.max_context_files.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_CONTEXT_TOKENS,
        &g.max_context_tokens.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_MAP_TOKENS,
        &g.max_map_tokens.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_SEARCH_RESULTS,
        &g.max_search_results.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_DISCOVERY_TIMEOUT,
        &g.discovery_timeout_seconds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_LOG_RETENTION_DAYS,
        &g.log_retention_days.to_string(),
    )
}

/// Phase 7 G4: the local day the 80 % daily-budget warning was last shown.
pub fn budget_warning_day(conn: &Connection) -> Result<Option<String>, StoreError> {
    read(conn, KEY_BUDGET_WARNING_DAY)
}

pub fn set_budget_warning_day(conn: &Connection, day: &str) -> Result<(), StoreError> {
    write(conn, KEY_BUDGET_WARNING_DAY, day)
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

fn read_f64(conn: &Connection, key: &str) -> Result<Option<f64>, StoreError> {
    match read(conn, key)? {
        None => Ok(None),
        Some(raw) => raw
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Some)
            .ok_or_else(|| StoreError::MalformedSetting {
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

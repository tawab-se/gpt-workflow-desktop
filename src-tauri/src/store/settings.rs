//! Typed settings access.
//!
//! The table underneath is key/value, but that shape stops at this module's
//! boundary. Callers get a `Settings` struct, so a typo in a key name is a
//! compile error rather than a silently missing value.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::StoreError;
use crate::constants::{
    provider_base_url, ANTHROPIC_PROVIDER_ACCOUNT, BUILD_TIMEOUT_SECONDS, CANVAS_WIDTH_DEFAULT,
    CANVAS_WIDTH_MAX, CANVAS_WIDTH_MIN, DAILY_BUDGET_USD, DEFAULT_PROVIDER,
    DEFAULT_PROVIDER_BASE_URL, DEFAULT_THEME, DISCOVERY_TIMEOUT_SECONDS, LOG_RETENTION_DAYS,
    MAX_AGENT_ROUNDS, MAX_AGENT_TOOL_TOKENS, MAX_CONTEXT_FILES, MAX_CONTEXT_TOKENS,
    MAX_EXCERPT_CHARS, MAX_FILES_PER_TOOL_CALL, MAX_LOCAL_TOOL_CALLS, MAX_MAP_TOKENS,
    MAX_REPAIR_ATTEMPTS, MAX_SEARCH_RESULTS, MAX_VERIFY_CALLS, MAX_WEB_SEARCH_CALLS, PANEL_TABS,
    PANEL_WIDTH_DEFAULT, PROVIDERS, RAIL_WIDTH_DEFAULT, READINESS_TIMEOUT_SECONDS, RUN_BUDGET_USD,
    START_TIMEOUT_SECONDS, TEST_TIMEOUT_SECONDS, THEMES, VERIFY_TIMEOUT_SECONDS,
};

const KEY_PROVIDER_BASE_URL: &str = "provider_base_url";
const KEY_PROVIDER: &str = "provider";
const KEY_MODEL: &str = "model";
const KEY_UTILITY_MODEL: &str = "utility_model";
const KEY_PROVIDER_TRANSPORT: &str = "provider_transport";
const KEY_AGENTIC_RETRIEVAL_ENABLED: &str = "agentic_retrieval_enabled";
const KEY_WEB_SEARCH_ENABLED: &str = "web_search_enabled";
/// Debug-only capture of the raw `propose_changeset` payload (see
/// `debug_capture_raw_proposals`). Deliberately absent from `Settings` and the
/// Settings UI: it writes file contents into the activity log, so turning it
/// on is a deliberate act by whoever is debugging, not a user preference.
const KEY_DEBUG_CAPTURE_RAW_PROPOSALS: &str = "debug_capture_raw_proposals";
/// The environment escape hatch, for a session started from a terminal.
const ENV_DEBUG_CAPTURE_RAW_PROPOSALS: &str = "DEVLOOP_DEBUG_RAW_PROPOSALS";
const KEY_LAUNCH_COUNT: &str = "launch_count";
const KEY_ACTIVE_PROJECT_ID: &str = "active_project_id";
const KEY_BUDGET_WARNING_DAY: &str = "budget_warning_day";
const KEY_UI_RAIL_COLLAPSED: &str = "ui_rail_collapsed";
const KEY_UI_PANEL_OPEN: &str = "ui_panel_open";
const KEY_UI_PANEL_TAB: &str = "ui_panel_tab";
const KEY_UI_RAIL_WIDTH: &str = "ui_rail_width";
const KEY_UI_PANEL_WIDTH: &str = "ui_panel_width";
const KEY_UI_CANVAS_OPEN: &str = "ui_canvas_open";
const KEY_UI_CANVAS_WIDTH: &str = "ui_canvas_width";
const KEY_UI_THEME: &str = "ui_theme";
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
const KEY_GUARD_MAX_AGENT_ROUNDS: &str = "guard_max_agent_rounds";
const KEY_GUARD_MAX_LOCAL_TOOL_CALLS: &str = "guard_max_local_tool_calls";
const KEY_GUARD_MAX_VERIFY_CALLS: &str = "guard_max_verify_calls";
const KEY_GUARD_VERIFY_TIMEOUT: &str = "guard_verify_timeout_seconds";
const KEY_GUARD_MAX_WEB_SEARCH_CALLS: &str = "guard_max_web_search_calls";
const KEY_GUARD_MAX_AGENT_TOOL_TOKENS: &str = "guard_max_agent_tool_tokens";
const KEY_GUARD_MAX_FILES_PER_TOOL_CALL: &str = "guard_max_files_per_tool_call";

/// The wire format a provider speaks. OpenAI takes the Responses API and
/// Anthropic its Messages API, so this follows the provider rather than being
/// chosen: there is no combination a user could pick that would work better.
fn provider_transport_for(provider: &str) -> &'static str {
    if provider == ANTHROPIC_PROVIDER_ACCOUNT {
        "auto"
    } else {
        "responses"
    }
}

/// User-facing settings that survive a restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub provider: String,
    pub provider_base_url: String,
    /// Selected from bundled and provider-discovered dropdown choices.
    pub model: String,
    /// The model for mechanical steps — reformat, repair, finalization —
    /// which transform something already decided rather than reasoning about
    /// the project. Empty means "use the main model", so an untouched install
    /// behaves exactly as before. It uses the same provider as `model`.
    pub utility_model: String,
    pub provider_transport: String,
    pub agentic_retrieval_enabled: bool,
    pub web_search_enabled: bool,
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
            provider: DEFAULT_PROVIDER.to_owned(),
            provider_base_url: DEFAULT_PROVIDER_BASE_URL.to_owned(),
            model: "gpt-5.6".to_owned(),
            utility_model: String::new(),
            provider_transport: provider_transport_for(DEFAULT_PROVIDER).to_owned(),
            agentic_retrieval_enabled: true,
            web_search_enabled: true,
            active_project_id: None,
            ui: UiSettings::default(),
            guards: GuardSettings::default(),
        }
    }
}

impl Settings {
    pub fn responses_enabled(&self) -> bool {
        self.provider != ANTHROPIC_PROVIDER_ACCOUNT
    }

    pub fn agent_enabled(&self) -> bool {
        self.agentic_retrieval_enabled
    }

    /// The mechanical steps — reformat, repair, finalization — do not reason
    /// about the project, they transform something already decided. Routing
    /// them to the utility model keeps the top model for the work that needs
    /// it. Blank means the user has not configured one, so the main model
    /// stands.
    pub fn utility_model(&self) -> &str {
        let configured = self.utility_model.trim();
        if configured.is_empty() {
            &self.model
        } else {
            configured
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
    pub canvas_open: bool,
    pub canvas_width: i64,
    /// `dark`, `light`, or `system` to follow the desktop's own setting.
    ///
    /// Stored rather than inferred every launch: someone who chose light meant
    /// light, and having it flip because the operating system changed at sunset
    /// would be the app overriding them.
    pub theme: String,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            rail_collapsed: false,
            panel_open: true,
            panel_tab: PANEL_TABS[0].to_owned(),
            theme: DEFAULT_THEME.to_owned(),
            rail_width: RAIL_WIDTH_DEFAULT,
            panel_width: PANEL_WIDTH_DEFAULT,
            canvas_open: false,
            canvas_width: CANVAS_WIDTH_DEFAULT,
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
    pub max_agent_rounds: i64,
    pub max_local_tool_calls: i64,
    pub max_web_search_calls: i64,
    pub max_agent_tool_tokens: i64,
    pub max_files_per_tool_call: i64,
    pub max_verify_calls: i64,
    pub verify_timeout_seconds: i64,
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
            max_agent_rounds: MAX_AGENT_ROUNDS,
            max_local_tool_calls: MAX_LOCAL_TOOL_CALLS,
            max_web_search_calls: MAX_WEB_SEARCH_CALLS,
            max_agent_tool_tokens: MAX_AGENT_TOOL_TOKENS,
            max_files_per_tool_call: MAX_FILES_PER_TOOL_CALL,
            max_verify_calls: MAX_VERIFY_CALLS,
            verify_timeout_seconds: VERIFY_TIMEOUT_SECONDS,
        }
    }
}

pub fn get(conn: &Connection) -> Result<Settings, StoreError> {
    let defaults = Settings::default();
    let g = &defaults.guards;
    // Only two providers exist. A row saved by an older build may still say
    // `custom`; it is read as the default rather than handed back, so the app
    // never starts on a provider the interface cannot represent.
    let provider = read(conn, KEY_PROVIDER)?
        .filter(|saved| PROVIDERS.contains(&saved.as_str()))
        .unwrap_or_else(|| defaults.provider.clone());
    Ok(Settings {
        // Both derived from the provider, never read back from the table: the
        // endpoint is published, and the transport each provider speaks is a
        // property of that provider rather than a user preference.
        provider_base_url: provider_base_url(&provider).to_owned(),
        provider_transport: provider_transport_for(&provider).to_owned(),
        provider,
        model: read(conn, KEY_MODEL)?.unwrap_or(defaults.model),
        utility_model: read(conn, KEY_UTILITY_MODEL)?.unwrap_or(defaults.utility_model),
        agentic_retrieval_enabled: read_bool(conn, KEY_AGENTIC_RETRIEVAL_ENABLED)?
            .unwrap_or(defaults.agentic_retrieval_enabled),
        // Always on. Kept in the struct because the Agent and the prompt both
        // read it, but no longer a setting anyone can turn off.
        web_search_enabled: true,
        active_project_id: read_i64(conn, KEY_ACTIVE_PROJECT_ID)?,
        ui: UiSettings {
            rail_collapsed: read_bool(conn, KEY_UI_RAIL_COLLAPSED)?
                .unwrap_or(defaults.ui.rail_collapsed),
            panel_open: read_bool(conn, KEY_UI_PANEL_OPEN)?.unwrap_or(defaults.ui.panel_open),
            panel_tab: read(conn, KEY_UI_PANEL_TAB)?.unwrap_or(defaults.ui.panel_tab),
            rail_width: read_i64(conn, KEY_UI_RAIL_WIDTH)?.unwrap_or(defaults.ui.rail_width),
            panel_width: read_i64(conn, KEY_UI_PANEL_WIDTH)?.unwrap_or(defaults.ui.panel_width),
            canvas_open: read_bool(conn, KEY_UI_CANVAS_OPEN)?.unwrap_or(defaults.ui.canvas_open),
            // Clamped, not just read: a width saved when the ceiling was
            // higher would otherwise load fine and then be refused by
            // `update_settings` on the next layout change, leaving the user
            // with a preview they cannot resize.
            canvas_width: read_i64(conn, KEY_UI_CANVAS_WIDTH)?
                .unwrap_or(defaults.ui.canvas_width)
                .clamp(CANVAS_WIDTH_MIN, CANVAS_WIDTH_MAX),
            // An unrecognised value falls back rather than failing: a settings
            // row from a newer build must not stop this one from starting.
            theme: read(conn, KEY_UI_THEME)?
                .filter(|value| THEMES.contains(&value.as_str()))
                .unwrap_or_else(|| defaults.ui.theme.clone()),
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
            max_agent_rounds: read_i64(conn, KEY_GUARD_MAX_AGENT_ROUNDS)?
                .unwrap_or(g.max_agent_rounds),
            max_local_tool_calls: read_i64(conn, KEY_GUARD_MAX_LOCAL_TOOL_CALLS)?
                .unwrap_or(g.max_local_tool_calls),
            max_verify_calls: read_i64(conn, KEY_GUARD_MAX_VERIFY_CALLS)?
                .unwrap_or(g.max_verify_calls),
            verify_timeout_seconds: read_i64(conn, KEY_GUARD_VERIFY_TIMEOUT)?
                .unwrap_or(g.verify_timeout_seconds),
            max_web_search_calls: read_i64(conn, KEY_GUARD_MAX_WEB_SEARCH_CALLS)?
                .unwrap_or(g.max_web_search_calls),
            max_agent_tool_tokens: read_i64(conn, KEY_GUARD_MAX_AGENT_TOOL_TOKENS)?
                .unwrap_or(g.max_agent_tool_tokens),
            max_files_per_tool_call: read_i64(conn, KEY_GUARD_MAX_FILES_PER_TOOL_CALL)?
                .unwrap_or(g.max_files_per_tool_call),
        },
    })
}

pub fn update(conn: &Connection, settings: &Settings) -> Result<(), StoreError> {
    write(conn, KEY_PROVIDER, &settings.provider)?;
    // The base URL and the transport follow the provider, so they are written
    // from it rather than from the incoming struct. A stale value in a request
    // then cannot pin the app to an endpoint the provider does not serve.
    write(
        conn,
        KEY_PROVIDER_BASE_URL,
        provider_base_url(&settings.provider),
    )?;
    write(conn, KEY_MODEL, &settings.model)?;
    write(conn, KEY_UTILITY_MODEL, &settings.utility_model)?;
    write(
        conn,
        KEY_PROVIDER_TRANSPORT,
        provider_transport_for(&settings.provider),
    )?;
    write(
        conn,
        KEY_AGENTIC_RETRIEVAL_ENABLED,
        bool_to_str(settings.agentic_retrieval_enabled),
    )?;
    write(
        conn,
        KEY_WEB_SEARCH_ENABLED,
        bool_to_str(settings.web_search_enabled),
    )?;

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
    write(conn, KEY_UI_CANVAS_OPEN, bool_to_str(ui.canvas_open))?;
    write(conn, KEY_UI_CANVAS_WIDTH, &ui.canvas_width.to_string())?;
    write(conn, KEY_UI_THEME, &ui.theme)?;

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
    )?;
    write(
        conn,
        KEY_GUARD_MAX_AGENT_ROUNDS,
        &g.max_agent_rounds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_LOCAL_TOOL_CALLS,
        &g.max_local_tool_calls.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_VERIFY_CALLS,
        &g.max_verify_calls.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_VERIFY_TIMEOUT,
        &g.verify_timeout_seconds.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_WEB_SEARCH_CALLS,
        &g.max_web_search_calls.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_AGENT_TOOL_TOKENS,
        &g.max_agent_tool_tokens.to_string(),
    )?;
    write(
        conn,
        KEY_GUARD_MAX_FILES_PER_TOOL_CALL,
        &g.max_files_per_tool_call.to_string(),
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

/// Whether to record the verbatim `propose_changeset` arguments alongside the
/// metadata-only audit row.
///
/// Off unless explicitly asked for, by either the `debug_capture_raw_proposals`
/// settings row or the `DEVLOOP_DEBUG_RAW_PROPOSALS` environment variable. The
/// captured payload carries whole file bodies, which is exactly why the audit
/// trail is metadata-only the rest of the time — but without it a malformed
/// proposal cannot be diagnosed at all, only observed.
///
/// A corrupt row reads as "off": a debug aid must never break a turn.
pub fn debug_capture_raw_proposals(conn: &Connection) -> bool {
    if std::env::var(ENV_DEBUG_CAPTURE_RAW_PROPOSALS)
        .is_ok_and(|value| matches!(value.as_str(), "1" | "true"))
    {
        return true;
    }
    read_bool(conn, KEY_DEBUG_CAPTURE_RAW_PROPOSALS)
        .ok()
        .flatten()
        .unwrap_or(false)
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

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// A width saved when the preview's ceiling was higher must come back
    /// inside the new range. Left unclamped it loaded fine and was then
    /// refused by `update_settings` on the next layout change, which left the
    /// preview unresizable.
    #[test]
    fn a_canvas_width_from_a_wider_ceiling_is_brought_into_range() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_UI_CANVAS_WIDTH, "1600").unwrap();
        assert_eq!(get(&conn).unwrap().ui.canvas_width, CANVAS_WIDTH_MAX);
    }

    #[test]
    fn a_canvas_width_inside_the_range_is_left_alone() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_UI_CANVAS_WIDTH, "820").unwrap();
        assert_eq!(get(&conn).unwrap().ui.canvas_width, 820);
    }

    /// The theme survives a restart, which is the whole point of storing it
    /// rather than resolving the system preference every launch.
    #[test]
    fn a_saved_theme_is_read_back() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_UI_THEME, "light").unwrap();
        assert_eq!(get(&conn).unwrap().ui.theme, "light");
    }

    /// A value this build does not know — a row written by a newer one — must
    /// fall back rather than stop the app from starting.
    #[test]
    fn an_unrecognised_theme_falls_back_to_the_default() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_UI_THEME, "solarized").unwrap();
        assert_eq!(get(&conn).unwrap().ui.theme, DEFAULT_THEME);
    }

    /// An install from before the theme existed opens dark, which is the
    /// palette it was already using.
    #[test]
    fn an_install_with_no_theme_row_opens_dark() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        assert_eq!(get(&conn).unwrap().ui.theme, "dark");
    }

    #[test]
    fn a_saved_custom_provider_falls_back_to_the_default() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_PROVIDER, "custom").unwrap();
        write(&conn, KEY_PROVIDER_BASE_URL, "https://my-endpoint.test/v1").unwrap();
        let s = get(&conn).unwrap();
        assert_eq!(s.provider, DEFAULT_PROVIDER);
        assert_eq!(s.provider_base_url, DEFAULT_PROVIDER_BASE_URL);
    }

    #[test]
    fn the_base_url_follows_the_provider() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_PROVIDER, ANTHROPIC_PROVIDER_ACCOUNT).unwrap();
        let s = get(&conn).unwrap();
        assert_eq!(s.provider_base_url, crate::constants::ANTHROPIC_BASE_URL);
        assert!(!s.responses_enabled());
    }

    #[test]
    fn web_search_is_always_on() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        write(&conn, KEY_WEB_SEARCH_ENABLED, "false").unwrap();
        assert!(get(&conn).unwrap().web_search_enabled);
    }

    #[test]
    fn an_unset_utility_model_means_the_main_model() {
        let settings = Settings {
            model: "gpt-5.6".to_owned(),
            utility_model: String::new(),
            ..Settings::default()
        };
        assert_eq!(settings.utility_model(), "gpt-5.6");
    }

    #[test]
    fn a_blank_utility_model_is_not_treated_as_a_model_name() {
        // Whitespace is what a user leaves behind after clearing the field.
        let settings = Settings {
            model: "gpt-5.6".to_owned(),
            utility_model: "   ".to_owned(),
            ..Settings::default()
        };
        assert_eq!(settings.utility_model(), "gpt-5.6");
    }

    #[test]
    fn a_configured_utility_model_is_used() {
        let settings = Settings {
            model: "gpt-5.6".to_owned(),
            utility_model: "gpt-4.1-mini".to_owned(),
            ..Settings::default()
        };
        assert_eq!(settings.utility_model(), "gpt-4.1-mini");
    }

    #[test]
    fn the_utility_model_round_trips() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();
        let mut settings = get(&conn).unwrap();
        assert_eq!(settings.utility_model, "", "defaults to the main model");
        settings.utility_model = "gpt-4.1-mini".to_owned();
        update(&conn, &settings).unwrap();
        assert_eq!(get(&conn).unwrap().utility_model, "gpt-4.1-mini");
    }
}

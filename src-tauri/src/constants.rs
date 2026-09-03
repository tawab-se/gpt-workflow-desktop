//! Every limit and default in AGENTS.md section 14, in one place.
//!
//! Section 26 requires exactly one constants module per side; `src/lib/constants.ts`
//! is the frontend mirror. All thirteen guards are defined here even though the
//! Basic settings tier will not surface all of them (PLAN decision 12) — enforcement
//! lives in the Runner and is independent of what the UI chooses to show.

/// Section 14 guards.
///
/// A limit of 0 is valid and means "apply, run the pipeline, never repair",
/// which is why this is unsigned rather than signed with a sentinel.
pub const MAX_REPAIR_ATTEMPTS: u32 = 3;
pub const RUN_BUDGET_USD: f64 = 2.00;
pub const DAILY_BUDGET_USD: f64 = 20.00;
pub const MAX_EXCERPT_CHARS: usize = 12_000;
pub const BUILD_TIMEOUT_SECONDS: u64 = 600;
pub const START_TIMEOUT_SECONDS: u64 = 120;
pub const TEST_TIMEOUT_SECONDS: u64 = 600;
pub const READINESS_TIMEOUT_SECONDS: u64 = 60;
pub const MAX_CONTEXT_FILES: usize = 400;
pub const MAX_CONTEXT_TOKENS: usize = 200_000;
pub const MAX_MAP_TOKENS: usize = 60_000;
pub const MAX_SEARCH_RESULTS: usize = 120;
pub const DISCOVERY_TIMEOUT_SECONDS: u64 = 15;

/// Image attachments (design references sent alongside a message). 8 MB
/// comfortably covers a full-resolution screenshot; every provider's own
/// vision limits sit well below that anyway.
pub const MAX_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 4;
pub const ALLOWED_ATTACHMENT_MIME_TYPES: [&str; 4] =
    ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// Application identity — **frozen**.
///
/// `APP_DIR_NAME` and `DB_FILE_NAME` are the address of the user's database;
/// `KEYRING_SERVICE` is half the key their API key is stored under. The
/// product is called DevAssist and these still say `DevLoop`, on purpose.
///
/// Renaming any of them silently orphans the data: the app starts clean, the
/// old database sits on disk unreferenced, and no error is raised anywhere.
/// That has already happened once here — moving the bundle identifier orphaned
/// `app.db` at migration 0 — and a careless find-and-replace of the product
/// name is exactly how it happens again.
///
/// Changing one on purpose means shipping a migration that moves the existing
/// data first. Section 21 fixes the keyring service name.
pub const APP_DIR_NAME: &str = "DevLoop";
pub const DB_FILE_NAME: &str = "devloop.db";
/// Dev servers this launch has started, kept beside the database so the next
/// launch can clean up after a crash (`exec::orphans`). Not identity: losing
/// this file costs one sweep, never any user data.
pub const RUNNING_SERVERS_FILE: &str = "running-servers.json";
pub const KEYRING_SERVICE: &str = "DevLoop";

/// Section 16: the model name is never hardcoded, but the endpoint has a
/// sensible default the user can change.
pub const DEFAULT_PROVIDER: &str = "openai";
pub const DEFAULT_PROVIDER_BASE_URL: &str = "https://api.openai.com/v1";
pub const OPENAI_PROVIDER_ACCOUNT: &str = "openai";
pub const ANTHROPIC_PROVIDER_ACCOUNT: &str = "anthropic";
pub const ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com/v1";
pub const PROVIDERS: [&str; 2] = [OPENAI_PROVIDER_ACCOUNT, ANTHROPIC_PROVIDER_ACCOUNT];

/// The endpoint for a provider. The base URL is not a user setting: both
/// providers publish one address, so it is derived rather than typed and
/// stored.
pub fn provider_base_url(provider: &str) -> &'static str {
    if provider == ANTHROPIC_PROVIDER_ACCOUNT {
        ANTHROPIC_BASE_URL
    } else {
        DEFAULT_PROVIDER_BASE_URL
    }
}

/// Chrome geometry for the section 20 layout, in CSS pixels.
///
/// The defaults seed a fresh `settings` table and the bounds are what
/// `update_settings` validates a persisted layout against, so they live here
/// rather than in the layout store. `src/lib/constants.ts` mirrors them and
/// adds the two the backend never needs.
pub const RAIL_WIDTH_DEFAULT: i64 = 288;
pub const RAIL_WIDTH_MIN: i64 = 180;
pub const RAIL_WIDTH_MAX: i64 = 360;
pub const PANEL_WIDTH_DEFAULT: i64 = 620;
pub const PANEL_WIDTH_MIN: i64 = 280;
pub const PANEL_WIDTH_MAX: i64 = 1100;
pub const CANVAS_WIDTH_DEFAULT: i64 = 720;
pub const CANVAS_WIDTH_MIN: i64 = 360;
/// Kept in step with `src/lib/constants.ts`: the preview's ceiling is set by
/// what the chat still needs beside it, not by how wide a page can be shown.
/// Lowering it here as well matters because this bound is what a persisted
/// layout is validated against — a wider value saved by an earlier build would
/// otherwise be accepted and restored.
pub const CANVAS_WIDTH_MAX: i64 = 1300;

/// The side panel tabs of section 20, in order. Also the accepted values of
/// the persisted `ui_panel_tab` setting.
pub const PANEL_TABS: [&str; 6] = ["activity", "diff", "history", "usage", "runs", "logs"];

/// The accepted values of the persisted `ui_theme` setting.
///
/// `system` follows the desktop's own light/dark preference; the other two are
/// the user overriding it. Dark is the default because it is the palette the
/// app was designed in.
pub const THEMES: [&str; 3] = ["system", "dark", "light"];
pub const DEFAULT_THEME: &str = "dark";

/// Ceiling on how many activity-log rows one `get_logs` call may return.
/// Section 13's spirit: never hand the UI an unbounded result set.
pub const MAX_LOG_ROWS: u32 = 500;

/// Ceiling on how many runs one `list_runs` call may return (Phase 4 D7).
pub const MAX_RUN_ROWS: u32 = 200;

/// Section 17 / Phase 7 G4: the completion size a pre-dispatch budget
/// estimate assumes. Actual usage reconciles it after the call.
pub const EXPECTED_COMPLETION_TOKENS: i64 = 4_000;

/// Section 18: activity-log retention, pruned at startup.
pub const LOG_RETENTION_DAYS: i64 = 30;
pub const MAX_AGENT_ROUNDS: i64 = 16;
pub const MAX_LOCAL_TOOL_CALLS: i64 = 60;
pub const MAX_WEB_SEARCH_CALLS: i64 = 3;
/// Verifications the Agent may run in one turn. Each spawns the project's own
/// build or test command, so this is deliberately small.
pub const MAX_VERIFY_CALLS: i64 = 2;
/// Ceiling on one verification. Well under a stage timeout: a build slow
/// enough to exceed this belongs in a run, not inside a turn.
pub const VERIFY_TIMEOUT_SECONDS: i64 = 180;
/// Deliberately close to, but under, a 200k context window. The Agent should
/// read whatever it needs, so this is not a rationing budget — it is the last
/// thing standing between a long retrieval turn and a hard provider error when
/// the request exceeds the window. Lower it only to cap spend, never to shape
/// behaviour.
pub const MAX_AGENT_TOOL_TOKENS: i64 = 150_000;
pub const MAX_FILES_PER_TOOL_CALL: i64 = 25;

/// Section 12 default shell, `cfg`-gated per PLAN decision 10 so Phase 5 has a
/// boundary to build against rather than a hardcode to unpick.
#[cfg(windows)]
pub const DEFAULT_SHELL: &str = "powershell";
#[cfg(not(windows))]
pub const DEFAULT_SHELL: &str = "sh";

#[cfg(test)]
mod tests {
    /// A tripwire, not a unit test.
    ///
    /// If this fails, the change was almost certainly a rename that meant to
    /// be cosmetic — the product is DevAssist, these three are not. Updating
    /// the expected values here to make it pass orphans every existing user's
    /// database and API key. See the note on `APP_DIR_NAME`.
    #[test]
    fn identity_is_frozen() {
        assert_eq!(super::APP_DIR_NAME, "DevLoop");
        assert_eq!(super::DB_FILE_NAME, "devloop.db");
        assert_eq!(super::KEYRING_SERVICE, "DevLoop");
    }
}

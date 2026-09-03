/**
 * Frontend mirror of `src-tauri/src/constants.rs`.
 *
 * AGENTS.md section 26 requires exactly one constants module per side. These
 * values are for display only — every guard is enforced in the Runner, never
 * in the UI (section 14).
 */

/** Section 14 guards. */
export const MAX_REPAIR_ATTEMPTS = 3;
export const RUN_BUDGET_USD = 2.0;
export const DAILY_BUDGET_USD = 20.0;
export const MAX_EXCERPT_CHARS = 12_000;
export const BUILD_TIMEOUT_SECONDS = 600;
export const START_TIMEOUT_SECONDS = 120;
export const TEST_TIMEOUT_SECONDS = 600;
export const READINESS_TIMEOUT_SECONDS = 60;
export const MAX_CONTEXT_FILES = 20;
export const MAX_CONTEXT_TOKENS = 24_000;
export const MAX_MAP_TOKENS = 2_000;
export const MAX_SEARCH_RESULTS = 40;
export const DISCOVERY_TIMEOUT_SECONDS = 15;
export const MAX_AGENT_ROUNDS = 16;
export const MAX_LOCAL_TOOL_CALLS = 60;
export const MAX_WEB_SEARCH_CALLS = 3;
export const MAX_AGENT_TOOL_TOKENS = 150_000;
export const MAX_FILES_PER_TOOL_CALL = 25;

/** Section 16: the endpoint has a default, the model name never does. */
export const DEFAULT_PROVIDER_BASE_URL = "https://api.openai.com/v1";

/**
 * Chrome geometry for the section 20 layout, in CSS pixels.
 *
 * The first six mirror `constants.rs`, because `update_settings` validates a
 * persisted layout against them. The last two are frontend-only: the backend
 * stores no collapsed width and never needs the centre column's floor.
 */
export const RAIL_WIDTH_DEFAULT = 288;
export const RAIL_WIDTH_MIN = 180;
export const RAIL_WIDTH_MAX = 360;
export const PANEL_WIDTH_DEFAULT = 620;
export const PANEL_WIDTH_MIN = 280;
export const PANEL_WIDTH_MAX = 1100;
export const CANVAS_WIDTH_DEFAULT = 720;
export const CANVAS_WIDTH_MIN = 360;
/**
 * The preview shares the window with the chat, so its ceiling is set by what
 * the chat still needs rather than by how wide a page can be shown.
 *
 * The ceiling is only reachable on a screen wide enough to give the chat its
 * floor as well: `CENTRE_WIDTH_MIN` is what actually holds the line, because
 * the splitter cannot push a neighbour below its minimum. On the default 1280
 * window the preview stops well short of this number regardless.
 *
 * 1300 sits comfortably above `DESKTOP_PREVIEW_WIDTH`, so a preview dragged to
 * full width shows the page at its rendering width with room spare rather than
 * scaling it.
 */
export const CANVAS_WIDTH_MAX = 1300;
/**
 * How often the preview re-checks that its server is still up. A stopped dev
 * server otherwise leaves the last painted page on screen indefinitely. The
 * check is a TCP connect, so this costs the server nothing.
 */
export const PREVIEW_POLL_MS = 5000;
export const RAIL_COLLAPSED_WIDTH = 48;
/**
 * The chat column's floor.
 *
 * 320 let the preview squeeze the transcript to a width where messages wrapped
 * every few words and the composer's buttons crowded each other. This is the
 * narrowest the chat stays readable at, and because the splitter cannot push a
 * neighbour below its minimum, it is also what stops the preview taking the
 * window.
 */
export const CENTRE_WIDTH_MIN = 440;
// Expanding the inspector widens it within the split (the centre chat column
// shrinks to its minimum but stays visible); it does not overlay the chat.
export const INSPECTOR_EXPANDED_WIDTH = 900;
export const INSPECTOR_EXPANDED_MAX = 1200;

/** How long a layout change sits before it is written to SQLite. */
export const LAYOUT_PERSIST_DEBOUNCE_MS = 300;

/** Rows the Logs tab asks for. `get_logs` clamps to its own ceiling. */
export const LOG_PAGE_SIZE = 200;

/** Mirror of `MAX_RUN_ROWS`: the most runs the Runs tab will ever be handed. */
export const MAX_RUN_ROWS = 200;

/** Section 18 retention default (Phase 7 G8), mirrored for the Limits tab. */
export const LOG_RETENTION_DAYS = 30;

/** The completion size a pre-dispatch budget estimate assumes (Phase 7 G4). */
export const EXPECTED_COMPLETION_TOKENS = 4_000;

/**
 * W7 diff viewer guards (AGENTS.md section 20 "Diff" tab, decision 15).
 *
 * A file whose longer side exceeds `DIFF_LARGE_FILE_LINES` renders collapsed
 * behind "Show diff". A file whose longer side exceeds
 * `DIFF_HIGHLIGHT_MAX_LINES` never gets syntax highlighting, even once
 * expanded — Shiki tokenising a huge file is the kind of cost the guard in
 * section 14's spirit exists to avoid, even though this particular ceiling
 * isn't one of the numbered ones.
 */
export const DIFF_LARGE_FILE_LINES = 2_000;
export const DIFF_HIGHLIGHT_MAX_LINES = 5_000;
/**
 * Past this, the diff is summarised rather than drawn.
 *
 * `react-diff-viewer-continued` renders every row, with no virtualisation, so
 * a generated file or a minified bundle in a proposal locks the window for as
 * long as it takes to lay out a hundred thousand rows. Collapsing by default
 * only postponed that to the moment someone clicked. The counts still tell the
 * user what changed, and the file itself is one click away in their editor.
 */
export const DIFF_MAX_RENDERED_LINES = 20_000;

/**
 * Pinned Shiki grammar set (W7). Fixed and small on purpose: every language
 * added here is another chunk fetched the first time the Diff tab highlights
 * anything.
 */
export const DIFF_HIGHLIGHT_LANGS = [
  "ts",
  "tsx",
  "js",
  "jsx",
  "json",
  "java",
  "xml",
  "html",
  "css",
  "yaml",
  "markdown",
  "rust",
  "csharp",
  "toml",
] as const;

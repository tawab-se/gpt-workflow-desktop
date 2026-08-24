import { invoke } from "@tauri-apps/api/core";

/**
 * The only bridge between UI and backend (AGENTS.md section 19).
 *
 * The frontend issues no SQL, touches no files, and never sees the API key.
 */

// Mirrors src-tauri/src/ipc/app_info.rs::AppInfo — kept in sync by hand.
export interface AppInfo {
  name: string;
  version: string;
  tauriVersion: string;
}

interface RawAppInfo {
  name: string;
  version: string;
  tauri_version: string;
}

/** Mirrors src-tauri/src/store/settings.rs::UiSettings. */
export interface UiSettings {
  railCollapsed: boolean;
  panelOpen: boolean;
  panelTab: string;
  railWidth: number;
  panelWidth: number;
}

/** Mirrors src-tauri/src/store/settings.rs::Settings, which serialises camelCase. */
export interface Settings {
  providerBaseUrl: string;
  model: string;
  ui: UiSettings;
}

/** Mirrors src-tauri/src/store/logs.rs::LogRow. */
export interface LogRow {
  id: number;
  level: string;
  scope: string;
  message: string;
  projectId: number | null;
  runId: number | null;
  dataJson: string | null;
  createdAt: string;
}

/** The four levels of section 18, plus the Logs tab's "no filter" option. */
export const LOG_LEVELS = ["debug", "info", "warn", "error"] as const;
export type LogLevel = (typeof LOG_LEVELS)[number];
export type LogLevelFilter = LogLevel | "all";

/** Section 19: every error carries a code and a message. */
export interface IpcError {
  code: string;
  message: string;
}

export function isIpcError(value: unknown): value is IpcError {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as IpcError).code === "string" &&
    typeof (value as IpcError).message === "string"
  );
}

/**
 * The message is for the user, the code is for the log. An error that is
 * neither shape still has to say something, so it falls back to its own text.
 */
export function describeError(value: unknown): string {
  if (isIpcError(value)) {
    console.error(`[ipc] ${value.code}`, value.message);
    return value.message;
  }
  console.error("[ipc] unknown error", value);
  return value instanceof Error ? value.message : "Something went wrong.";
}

export async function getAppInfo(): Promise<AppInfo> {
  const raw = await invoke<RawAppInfo>("get_app_info");
  return {
    name: raw.name,
    version: raw.version,
    tauriVersion: raw.tauri_version,
  };
}

export async function getSettings(): Promise<Settings> {
  return invoke<Settings>("get_settings");
}

export async function updateSettings(settings: Settings): Promise<Settings> {
  return invoke<Settings>("update_settings", { settings });
}

export async function getLaunchCount(): Promise<number> {
  return invoke<number>("get_launch_count");
}

/**
 * Newest first. "all" is expressed as an absent level rather than a magic
 * string, because the backend treats an unrecognised level as an error.
 */
export async function getLogs(
  level: LogLevelFilter,
  limit: number,
): Promise<LogRow[]> {
  return invoke<LogRow[]>("get_logs", {
    level: level === "all" ? null : level,
    limit,
  });
}

/**
 * Opens an address in the default browser. The scheme is validated in Rust
 * (section 22) — the frontend never reaches the shell itself, which is why the
 * window's capability set stays `core:default` + `opener:default`.
 */
export async function openAppUrl(url: string): Promise<void> {
  await invoke("open_app_url", { url });
}

// Secrets: the key value crosses this boundary once, inbound, and never returns.
// There is no getApiKey, by design (section 21).
export async function setApiKey(key: string): Promise<void> {
  await invoke("set_api_key", { key });
}

export async function hasApiKey(): Promise<boolean> {
  return invoke<boolean>("has_api_key");
}

export async function clearApiKey(): Promise<void> {
  await invoke("clear_api_key");
}

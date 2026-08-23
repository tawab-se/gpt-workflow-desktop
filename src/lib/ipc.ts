import { invoke } from "@tauri-apps/api/core";

// Mirrors src-tauri/src/app_info.rs::AppInfo — keep in sync by hand,
// this is the one typed round-trip proving the IPC bridge pattern.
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

export async function getAppInfo(): Promise<AppInfo> {
  const raw = await invoke<RawAppInfo>("get_app_info");
  return {
    name: raw.name,
    version: raw.version,
    tauriVersion: raw.tauri_version,
  };
}

// Secrets: the API key value itself never crosses this boundary.
// Only set/has/clear are exposed, and has/clear never return key material.
export async function setApiKey(key: string): Promise<void> {
  await invoke("set_api_key", { key });
}

export async function hasApiKey(): Promise<boolean> {
  return invoke<boolean>("has_api_key");
}

export async function clearApiKey(): Promise<void> {
  await invoke("clear_api_key");
}

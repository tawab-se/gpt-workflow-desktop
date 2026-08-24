import { create } from "zustand";

import * as ipc from "@/lib/ipc";

/** AGENTS.md section 5 requires one state library. PLAN decision D5 picked Zustand. */

type Phase = "loading" | "ready" | "error";

interface AppState {
  phase: Phase;
  error: string | null;
  appInfo: ipc.AppInfo | null;
  launchCount: number | null;
  settings: ipc.Settings | null;
  keyStored: boolean | null;

  load: () => Promise<void>;
  saveSettings: (settings: ipc.Settings) => Promise<boolean>;
  saveApiKey: (key: string) => Promise<boolean>;
  clearApiKey: () => Promise<boolean>;
  dismissError: () => void;
}

export const useAppStore = create<AppState>()((set) => ({
  phase: "loading",
  error: null,
  appInfo: null,
  launchCount: null,
  settings: null,
  keyStored: null,

  load: async () => {
    set({ phase: "loading", error: null });
    try {
      const [appInfo, launchCount, settings, keyStored] = await Promise.all([
        ipc.getAppInfo(),
        ipc.getLaunchCount(),
        ipc.getSettings(),
        ipc.hasApiKey(),
      ]);
      set({ phase: "ready", appInfo, launchCount, settings, keyStored });
    } catch (e) {
      set({ phase: "error", error: ipc.describeError(e) });
    }
  },

  saveSettings: async (settings) => {
    try {
      const saved = await ipc.updateSettings(settings);
      set({ settings: saved, error: null });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  saveApiKey: async (key) => {
    try {
      await ipc.setApiKey(key);
      // Deliberately not stored in client state — only whether one exists.
      set({ keyStored: true, error: null });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  clearApiKey: async () => {
    try {
      await ipc.clearApiKey();
      set({ keyStored: false, error: null });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  dismissError: () => set({ error: null }),
}));

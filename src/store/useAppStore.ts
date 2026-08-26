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
  refreshKeyStatus: (provider: ipc.ProviderId) => Promise<boolean>;
  saveApiKey: (provider: ipc.ProviderId, key: string) => Promise<boolean>;
  clearApiKey: (provider: ipc.ProviderId) => Promise<boolean>;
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
      const [appInfo, launchCount, settings] = await Promise.all([
        ipc.getAppInfo(),
        ipc.getLaunchCount(),
        ipc.getSettings(),
      ]);
      const keyStored = await ipc.hasApiKey(settings.provider);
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

  refreshKeyStatus: async (provider) => {
    try {
      const keyStored = await ipc.hasApiKey(provider);
      set({ keyStored, error: null });
      return keyStored;
    } catch (e) {
      set({ keyStored: false, error: ipc.describeError(e) });
      return false;
    }
  },

  saveApiKey: async (provider, key) => {
    try {
      await ipc.setApiKey(provider, key);
      // Deliberately not stored in client state — only whether one exists.
      set({ keyStored: true, error: null });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  clearApiKey: async (provider) => {
    try {
      await ipc.clearApiKey(provider);
      set({ keyStored: false, error: null });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  dismissError: () => set({ error: null }),
}));

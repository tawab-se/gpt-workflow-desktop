import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { AgentToolCall } from "@/lib/ipc";

interface AgentActivityState {
  callsByMessage: Record<number, AgentToolCall[]>;
  loaded: Record<number, boolean>;
  errors: Record<number, string | undefined>;
  ensureLoaded: (messageId: number) => Promise<void>;
  refresh: (messageId: number) => Promise<void>;
  clear: () => void;
}

/** One event subscription for the app, rather than two per assistant row. */
export const useAgentActivityStore = create<AgentActivityState>()((set, get) => {
  const refresh = async (messageId: number) => {
    try {
      const calls = await ipc.getAgentToolCalls(messageId);
      set((state) => ({
        callsByMessage: { ...state.callsByMessage, [messageId]: calls },
        loaded: { ...state.loaded, [messageId]: true },
        errors: { ...state.errors, [messageId]: undefined },
      }));
    } catch (error) {
      set((state) => ({
        loaded: { ...state.loaded, [messageId]: true },
        errors: { ...state.errors, [messageId]: ipc.describeError(error) },
      }));
    }
  };

  void ipc.onAgentToolStarted(({ messageId }) => void refresh(messageId));
  void ipc.onAgentToolCompleted(({ messageId }) => void refresh(messageId));

  return {
    callsByMessage: {},
    loaded: {},
    errors: {},
    ensureLoaded: async (messageId) => {
      if (get().loaded[messageId]) return;
      await refresh(messageId);
    },
    refresh,
    clear: () => set({ callsByMessage: {}, loaded: {}, errors: {} }),
  };
});

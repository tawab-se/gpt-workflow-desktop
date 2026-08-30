import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { AgentInputRequestEvent, AgentPlanEvent, AgentToolCall } from "@/lib/ipc";

interface AgentActivityState {
  callsByMessage: Record<number, AgentToolCall[]>;
  loaded: Record<number, boolean>;
  errors: Record<number, string | undefined>;
  plansByMessage: Record<number, AgentPlanEvent>;
  pendingInput: AgentInputRequestEvent | null;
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
  void ipc.onAgentPlanUpdated((plan) => set((state) => ({
    plansByMessage: { ...state.plansByMessage, [plan.messageId]: plan },
  })));
  void ipc.onAgentInputRequested((request) => set({ pendingInput: request }));
  void ipc.onAgentInputResolved(({ requestId }) => set((state) => ({
    pendingInput: state.pendingInput?.requestId === requestId ? null : state.pendingInput,
  })));

  return {
    callsByMessage: {},
    loaded: {},
    errors: {},
    plansByMessage: {},
    pendingInput: null,
    ensureLoaded: async (messageId) => {
      if (get().loaded[messageId]) return;
      await refresh(messageId);
    },
    refresh,
    clear: () => {
      const pending = get().pendingInput;
      if (pending) void ipc.cancelAgentInput(pending.messageId, pending.requestId).catch(() => {});
      set({ callsByMessage: {}, loaded: {}, errors: {}, plansByMessage: {}, pendingInput: null });
    },
  };
});

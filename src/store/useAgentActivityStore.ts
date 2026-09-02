import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { AgentInputRequestEvent, AgentPlanEvent, AgentToolCall } from "@/lib/ipc";

interface AgentActivityState {
  callsByMessage: Record<number, AgentToolCall[]>;
  loaded: Record<number, boolean>;
  errors: Record<number, string | undefined>;
  plansByMessage: Record<number, AgentPlanEvent>;
  /** Live narration for the turn in flight, keyed by message. Never persisted:
   *  it is cleared the moment the durable message completes. */
  thinkingByMessage: Record<number, string>;
  /**
   * What the turn is doing when it is not the model's own output — waiting out
   * a network outage, for one. Replaced rather than appended, and cleared as
   * soon as the turn produces anything, so a stale retry notice never sits
   * over a working stream.
   */
  statusByMessage: Record<number, string>;
  roundByMessage: Record<number, { round: number; maxRounds: number }>;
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
  void ipc.onAgentThinking(({ messageId, text }) => set((state) => ({
    thinkingByMessage: {
      ...state.thinkingByMessage,
      [messageId]: (state.thinkingByMessage[messageId] ?? "") + text,
    },
  })));

  void ipc.onAgentThinking(({ messageId }) => set((state) => {
    // Output arriving means the request got through, so whatever a retry was
    // reporting is over.
    if (state.statusByMessage[messageId] === undefined) return {};
    const status = { ...state.statusByMessage };
    delete status[messageId];
    return { statusByMessage: status };
  }));

  void ipc.onAgentStatus(({ messageId, text }) => set((state) => ({
    statusByMessage: { ...state.statusByMessage, [messageId]: text },
  })));
  void ipc.onAgentRoundStarted(({ messageId, round, maxRounds }) => set((state) => ({
    roundByMessage: { ...state.roundByMessage, [messageId]: { round, maxRounds } },
    // Each round narrates afresh; keeping the previous round's text would read
    // as one long confused monologue.
    thinkingByMessage: { ...state.thinkingByMessage, [messageId]: "" },
  })));
  // The durable answer supersedes the narration that produced it.
  void ipc.onMessageComplete(({ messageId }) => set((state) => {
    const thinking = { ...state.thinkingByMessage };
    const rounds = { ...state.roundByMessage };
    const status = { ...state.statusByMessage };
    delete thinking[messageId];
    delete rounds[messageId];
    delete status[messageId];
    return {
      thinkingByMessage: thinking,
      roundByMessage: rounds,
      statusByMessage: status,
    };
  }));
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
    thinkingByMessage: {},
    statusByMessage: {},
    roundByMessage: {},
    pendingInput: null,
    ensureLoaded: async (messageId) => {
      if (get().loaded[messageId]) return;
      await refresh(messageId);
    },
    refresh,
    clear: () => {
      const pending = get().pendingInput;
      if (pending) void ipc.cancelAgentInput(pending.messageId, pending.requestId).catch(() => {});
      set({
        callsByMessage: {},
        loaded: {},
        errors: {},
        plansByMessage: {},
        thinkingByMessage: {},
        statusByMessage: {},
        roundByMessage: {},
        pendingInput: null,
      });
    },
  };
});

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

/**
 * How many messages' activity is kept in memory at once.
 *
 * Keyed by message id and only cleared on a project switch, these maps grew for
 * as long as a session lasted — a long day in one project accumulated every
 * tool call of every turn. The transcript only ever shows the recent end of a
 * conversation, and anything older is one `ensureLoaded` away from coming back,
 * so the oldest entries are dropped rather than kept forever.
 */
const TRACKED_MESSAGES = 60;

/** The most recent `TRACKED_MESSAGES` keys — message ids ascend, so "recent"
 *  is simply "largest". */
function evict<T>(map: Record<number, T>): Record<number, T> {
  const keys = Object.keys(map).map(Number);
  if (keys.length <= TRACKED_MESSAGES) return map;
  const keep = new Set(keys.sort((a, b) => b - a).slice(0, TRACKED_MESSAGES));
  return Object.fromEntries(Object.entries(map).filter(([id]) => keep.has(Number(id))));
}

/** One event subscription for the app, rather than two per assistant row. */
export const useAgentActivityStore = create<AgentActivityState>()((set, get) => {
  const refresh = async (messageId: number) => {
    try {
      const calls = await ipc.getAgentToolCalls(messageId);
      set((state) => ({
        callsByMessage: evict({ ...state.callsByMessage, [messageId]: calls }),
        loaded: evict({ ...state.loaded, [messageId]: true }),
        errors: evict({ ...state.errors, [messageId]: undefined }),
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
  // A turn ends by completing, by failing, or by being stopped. All three
  // have to clear the live state: `running` is derived from `roundByMessage`,
  // so a failed turn that kept its round showed "Thinking…" under an error
  // message until the user switched projects.
  const settle = (messageId: number) => set((state) => {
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
  });

  void ipc.onMessageError(({ messageId }) => settle(messageId));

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
    plansByMessage: evict({ ...state.plansByMessage, [plan.messageId]: plan }),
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

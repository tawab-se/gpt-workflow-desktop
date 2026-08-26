import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { BudgetWarningEvent, ChatMessage, Conversation, UsageSummary } from "@/lib/ipc";

/**
 * Chat state (AGENTS.md §6/§19, phase-2-chat-and-diff.md W5).
 *
 * Event listeners are registered once, here, when the module loads — not per
 * component mount — so a `Transcript` remounting never double-subscribes and
 * a stream in flight survives a component swap (spec: "Event listeners
 * registered once in the store, not per component").
 *
 * Phase 3 adds `message:created` (rows the backend creates on its own —
 * the reformat feedback and its reply, decision C6) and the two
 * `changeset:*` events, which are how an assistant row learns its
 * `changesetId` without refetching the transcript.
 */

interface ChatState {
  projectId: number | null;
  conversations: Conversation[];
  archivedConversations: Conversation[];
  lastArchivedConversation: Conversation | null;
  activeConversationId: number | null;
  messages: ChatMessage[];
  /** The assistant message id currently streaming, or null. */
  streamingMessageId: number | null;
  /** Active provider work survives navigation away from its conversation. */
  activeStreams: Record<number, { projectId: number; messageId: number }>;
  sending: boolean;
  stopping: boolean;
  loadingConversations: boolean;
  loadingMessages: boolean;
  conversationError: string | null;
  messageError: string | null;
  streamError: string | null;
  /** §17 figures for the active conversation (Phase 7 G7). */
  usage: UsageSummary | null;
  /** The 80 % daily-budget notice, until dismissed (Phase 7 G4). */
  budgetWarning: BudgetWarningEvent | null;
  providerNotice: string | null;

  loadConversations: (projectId: number) => Promise<void>;
  loadUsage: () => Promise<void>;
  dismissBudgetWarning: () => void;
  dismissError: () => void;
  dismissProviderNotice: () => void;
  selectConversation: (id: number) => Promise<void>;
  newConversation: (projectId: number) => Promise<Conversation | null>;
  renameConversation: (id: number, title: string) => Promise<boolean>;
  deleteConversation: (id: number) => Promise<boolean>;
  deleteManyConversations: (ids: number[]) => Promise<boolean>;
  restoreConversation: (id: number) => Promise<boolean>;
  send: (projectId: number, content: string, contextPaths?: string[]) => Promise<boolean>;
  cancel: () => Promise<boolean>;
  resetForProject: (projectId: number | null) => void;
  clear: () => void;
}

/** First 60 chars of the first user message (spec: conversation title). */
export function titleFromContent(content: string): string {
  const trimmed = content.trim();
  return trimmed.length > 60 ? trimmed.slice(0, 60) : trimmed;
}

function upsertMessage(messages: ChatMessage[], message: ChatMessage): ChatMessage[] {
  const index = messages.findIndex((m) => m.id === message.id);
  if (index === -1) return [...messages, message];
  const next = messages.slice();
  next[index] = message;
  return next;
}

let fallbackNoticeSeen = false;

export const useChatStore = create<ChatState>()((set, get) => {
  // Registered once at module load (spec: not per component). Every handler
  // reads `get()` fresh so it never closes over a stale conversation.
  void ipc.onMessageDelta(({ messageId, text }) => {
    const state = get();
    if (state.activeConversationId === null) return;
    const existing = state.messages.find((m) => m.id === messageId);
    if (!existing) return;
    set({
      messages: upsertMessage(state.messages, {
        ...existing,
        content: existing.content + text,
      }),
      streamingMessageId: messageId,
    });
  });

  void ipc.onMessageComplete(({ messageId, stopped }) => {
    set((state) => ({
      messages: state.messages.map((message) =>
        message.id === messageId
          ? { ...message, deliveryStatus: stopped ? "cancelled" as const : "completed" as const }
          : message,
      ),
      streamingMessageId:
        state.streamingMessageId === messageId ? null : state.streamingMessageId,
      activeStreams: Object.fromEntries(
        Object.entries(state.activeStreams).filter(([, stream]) => stream.messageId !== messageId),
      ),
      stopping: false,
    }));
    void ipc.getMessage(messageId).then((message) => {
      const state = get();
      if (state.activeConversationId === message.conversationId) {
        set({ messages: upsertMessage(state.messages, message) });
      }
    }).catch(() => {});
  });

  void ipc.onMessageError(({ messageId, message }) => {
    const state = get();
    const existing = state.messages.find((m) => m.id === messageId);
    const stream = Object.values(state.activeStreams).find((item) => item.messageId === messageId);
    const errorIsVisible = !stream || stream.projectId === state.projectId;
    set({
      messages: existing
        ? upsertMessage(state.messages, {
            ...existing,
            content: existing.content || message,
            deliveryStatus: "failed",
          })
        : state.messages,
      streamingMessageId:
        state.streamingMessageId === messageId ? null : state.streamingMessageId,
      activeStreams: Object.fromEntries(
        Object.entries(state.activeStreams).filter(([, stream]) => stream.messageId !== messageId),
      ),
      stopping: false,
      streamError: errorIsVisible ? message : state.streamError,
    });
  });

  // A row the backend created without a `send` — only for the active
  // conversation; any other is picked up by `selectConversation` later.
  void ipc.onMessageCreated(({ message }) => {
    const state = get();
    if (state.activeConversationId !== message.conversationId) return;
    set({
      messages: upsertMessage(state.messages, message),
      streamingMessageId:
        message.role === "assistant" ? message.id : state.streamingMessageId,
    });
  });

  const attachChangeset = (messageId: number, changesetId: number) => {
    const state = get();
    const existing = state.messages.find((m) => m.id === messageId);
    if (!existing || existing.changesetId === changesetId) return;
    set({ messages: upsertMessage(state.messages, { ...existing, changesetId }) });
  };

  void ipc.onChangesetProposed(({ messageId, changesetId }) => {
    attachChangeset(messageId, changesetId);
  });

  void ipc.onChangesetInvalid(({ messageId, changesetId }) => {
    attachChangeset(messageId, changesetId);
  });

  // Phase 7: every completed call bumps `usage:updated`; the Composer's
  // live total reads `usage` (decision D13).
  void ipc.onUsageUpdated((conversationId) => {
    if (get().activeConversationId === conversationId) void get().loadUsage();
  });
  void ipc.onBudgetWarning((event) => set({ budgetWarning: event }));
  void ipc.onAgentFallback((event) => {
    if (!fallbackNoticeSeen && get().activeConversationId === event.conversationId) {
      fallbackNoticeSeen = true;
      set({ providerNotice: event.message });
    }
  });

  return {
    projectId: null,
    conversations: [],
    archivedConversations: [],
    lastArchivedConversation: null,
    activeConversationId: null,
    messages: [],
    streamingMessageId: null,
    activeStreams: {},
    sending: false,
    stopping: false,
    loadingConversations: false,
    loadingMessages: false,
    conversationError: null,
    messageError: null,
    streamError: null,
    usage: null,
    budgetWarning: null,
    providerNotice: null,

    loadUsage: async () => {
      const conversationId = get().activeConversationId;
      if (conversationId === null) return;
      try {
        const usage = await ipc.getUsageSummary(conversationId);
        if (get().activeConversationId !== conversationId) return;
        set({ usage });
      } catch {
        // A cost readout that cannot load shows nothing rather than a
        // stale figure (§17).
        set({ usage: null });
      }
    },

    dismissBudgetWarning: () => set({ budgetWarning: null }),
    dismissError: () => set({ conversationError: null, messageError: null, streamError: null }),
    dismissProviderNotice: () => set({ providerNotice: null }),

    loadConversations: async (projectId) => {
      set({ projectId, loadingConversations: true, conversationError: null });
      try {
        const [conversations, archivedConversations] = await Promise.all([
          ipc.listConversations(projectId),
          ipc.listArchivedConversations(projectId),
        ]);
        if (get().projectId !== projectId) return;
        set({ conversations, archivedConversations, loadingConversations: false });
      } catch (e) {
        if (get().projectId !== projectId) return;
        set({ loadingConversations: false, conversationError: ipc.describeError(e) });
      }
    },

    selectConversation: async (id) => {
      set({
        loadingMessages: true,
        conversationError: null,
        activeConversationId: id,
        messages: [],
        streamingMessageId: null,
      });
      try {
        const [, messages] = await ipc.getConversation(id);
        // The selection could have moved on while this was in flight.
        if (get().activeConversationId !== id) return;
        const stream = get().activeStreams[id];
        set({
          messages,
          loadingMessages: false,
          streamingMessageId: stream?.messageId ?? null,
        });
        void get().loadUsage();
      } catch (e) {
        if (get().activeConversationId !== id) return;
        set({ loadingMessages: false, conversationError: ipc.describeError(e) });
      }
    },

    newConversation: async (projectId) => {
      const state = get();
      if (state.projectId !== projectId) return null;
      const current = state.conversations.find((item) => item.id === state.activeConversationId);
      if (current && state.messages.length === 0 && !state.streamingMessageId) return current;
      set({ conversationError: null });
      try {
        const conversation = await ipc.createConversation(projectId);
        if (get().projectId !== projectId) return conversation;
        set((s) => ({
          conversations: [conversation, ...s.conversations],
          activeConversationId: conversation.id,
          messages: [],
          streamingMessageId: null,
          usage: null,
        }));
        return conversation;
      } catch (e) {
        set({ conversationError: ipc.describeError(e) });
        return null;
      }
    },

    renameConversation: async (id, title) => {
      const trimmed = title.trim();
      if (!trimmed) return false;
      set({ conversationError: null });
      try {
        await ipc.renameConversation(id, trimmed);
        set((s) => ({
          conversations: s.conversations.map((c) =>
            c.id === id ? { ...c, title: trimmed } : c,
          ),
        }));
        return true;
      } catch (e) {
        set({ conversationError: ipc.describeError(e) });
        return false;
      }
    },

    // "Delete" archives the row rather than dropping it, matching every
    // other destructive action in this app — reversible by design, never a
    // hard delete a user cannot walk back.
    deleteConversation: async (id) => {
      set({ conversationError: null });
      try {
        await ipc.archiveConversation(id);
        set((s) => ({
          archivedConversations: [
            ...(s.conversations.find((c) => c.id === id)
              ? [{ ...s.conversations.find((c) => c.id === id)!, archived: true }]
              : []),
            ...s.archivedConversations,
          ],
          lastArchivedConversation: s.conversations.find((c) => c.id === id) ?? null,
          conversations: s.conversations.filter((c) => c.id !== id),
          ...(s.activeConversationId === id
            ? { activeConversationId: null, messages: [], streamingMessageId: null, usage: null }
            : {}),
        }));
        return true;
      } catch (e) {
        set({ conversationError: ipc.describeError(e) });
        return false;
      }
    },

    // Same reversible archive as `deleteConversation`, run over every
    // selected id — one failure still leaves the others removed rather than
    // rolling everything back, since a bulk delete is a set of independent
    // actions, not a transaction.
    deleteManyConversations: async (ids) => {
      set({ conversationError: null });
      const results = await Promise.allSettled(ids.map((id) => ipc.archiveConversation(id)));
      const deletedIds = new Set(
        ids.filter((_, i) => results[i]?.status === "fulfilled"),
      );
      set((s) => {
        const newlyArchived = s.conversations
          .filter((conversation) => deletedIds.has(conversation.id))
          .map((conversation) => ({ ...conversation, archived: true }));
        const conversations = s.conversations.filter((c) => !deletedIds.has(c.id));
        const activeConversationId =
          s.activeConversationId !== null && deletedIds.has(s.activeConversationId)
            ? null
            : s.activeConversationId;
        return activeConversationId === s.activeConversationId
          ? { conversations, archivedConversations: [...newlyArchived, ...s.archivedConversations] }
          : { conversations, archivedConversations: [...newlyArchived, ...s.archivedConversations], activeConversationId, messages: [], streamingMessageId: null, usage: null };
      });
      const failed = results.find((r) => r.status === "rejected");
      if (failed && failed.status === "rejected") {
        set({ conversationError: ipc.describeError(failed.reason) });
        return false;
      }
      return true;
    },

    restoreConversation: async (id) => {
      const projectId = get().projectId;
      if (projectId === null) return false;
      set({ conversationError: null });
      try {
        const conversation = await ipc.restoreConversation(id, projectId);
        if (get().projectId !== projectId) return true;
        set((s) => ({
          conversations: [conversation, ...s.conversations],
          archivedConversations: s.archivedConversations.filter((item) => item.id !== id),
          lastArchivedConversation: s.lastArchivedConversation?.id === id ? null : s.lastArchivedConversation,
        }));
        return true;
      } catch (e) {
        set({ conversationError: ipc.describeError(e) });
        return false;
      }
    },

    send: async (projectId, content, contextPaths = []) => {
      const conversationId = get().activeConversationId;
      if (conversationId === null || get().sending || get().activeStreams[conversationId]) return false;
      set({ messageError: null, streamError: null, sending: true });
      try {
        const result = await ipc.sendMessage({
          conversationId,
          projectId,
          content,
          contextPaths,
        });
        const isFirstMessage = get().activeConversationId === conversationId && get().messages.length === 0;
        set((s) => ({
          ...(s.activeConversationId === conversationId
            ? {
                messages: [
                  ...s.messages,
                  result.userMessage,
                  {
                    id: result.assistantMessageId,
                    conversationId,
                    role: "assistant" as const,
                    content: "",
                    changesetId: null,
                    annotationsJson: "[]",
                    deliveryStatus: "streaming",
                    createdAt: new Date().toISOString(),
                  },
                ],
                streamingMessageId: result.assistantMessageId,
              }
            : {}),
          activeStreams: {
            ...s.activeStreams,
            [conversationId]: { projectId, messageId: result.assistantMessageId },
          },
          sending: false,
        }));

        // The title is derived client-side from the first user message and
        // persisted so the rail reflects it without waiting on a re-fetch.
        if (isFirstMessage) {
          const title = titleFromContent(content);
          void ipc
            .renameConversation(conversationId, title)
            .then(() => {
              set((s) => ({
                conversations: s.conversations.map((c) =>
                  c.id === conversationId ? { ...c, title } : c,
                ),
              }));
            })
            .catch((e) => set({ conversationError: ipc.describeError(e) }));
        }
        return true;
      } catch (e) {
        set({ messageError: ipc.describeError(e), sending: false });
        return false;
      }
    },

    cancel: async () => {
      const messageId = get().streamingMessageId;
      if (messageId === null || get().stopping) return false;
      set({ stopping: true, streamError: null });
      try {
        await ipc.cancelMessage(messageId);
        return true;
      } catch (e) {
        set({ streamError: ipc.describeError(e), stopping: false });
        return false;
      }
    },

    resetForProject: (projectId) =>
      set({
        projectId,
        conversations: [],
        archivedConversations: [],
        lastArchivedConversation: null,
        activeConversationId: null,
        messages: [],
        streamingMessageId: null,
        loadingConversations: projectId !== null,
        loadingMessages: false,
        conversationError: null,
        messageError: null,
        streamError: null,
        sending: false,
        stopping: false,
        usage: null,
        providerNotice: null,
      }),

    clear: () =>
      set({
        projectId: null,
        conversations: [],
        archivedConversations: [],
        lastArchivedConversation: null,
        activeConversationId: null,
        messages: [],
        streamingMessageId: null,
        activeStreams: {},
        sending: false,
        stopping: false,
        conversationError: null,
        messageError: null,
        streamError: null,
        usage: null,
      }),
  };
});

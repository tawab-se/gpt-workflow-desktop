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
  conversations: Conversation[];
  activeConversationId: number | null;
  messages: ChatMessage[];
  /** The assistant message id currently streaming, or null. */
  streamingMessageId: number | null;
  loadingConversations: boolean;
  loadingMessages: boolean;
  error: string | null;
  /** §17 figures for the active conversation (Phase 7 G7). */
  usage: UsageSummary | null;
  /** The 80 % daily-budget notice, until dismissed (Phase 7 G4). */
  budgetWarning: BudgetWarningEvent | null;

  loadConversations: (projectId: number) => Promise<void>;
  loadUsage: () => Promise<void>;
  dismissBudgetWarning: () => void;
  dismissError: () => void;
  selectConversation: (id: number) => Promise<void>;
  newConversation: (projectId: number) => Promise<Conversation | null>;
  renameConversation: (id: number, title: string) => Promise<boolean>;
  deleteConversation: (id: number) => Promise<boolean>;
  deleteManyConversations: (ids: number[]) => Promise<boolean>;
  send: (projectId: number, content: string, attachedPaths?: string[]) => Promise<void>;
  cancel: () => Promise<void>;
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

  void ipc.onMessageComplete(({ messageId }) => {
    set((state) => ({
      streamingMessageId:
        state.streamingMessageId === messageId ? null : state.streamingMessageId,
    }));
  });

  void ipc.onMessageError(({ messageId, message }) => {
    const state = get();
    const existing = state.messages.find((m) => m.id === messageId);
    set({
      messages: existing
        ? upsertMessage(state.messages, {
            ...existing,
            content: existing.content || message,
          })
        : state.messages,
      streamingMessageId:
        state.streamingMessageId === messageId ? null : state.streamingMessageId,
      error: message,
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

  return {
    conversations: [],
    activeConversationId: null,
    messages: [],
    streamingMessageId: null,
    loadingConversations: false,
    loadingMessages: false,
    error: null,
    usage: null,
    budgetWarning: null,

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
    dismissError: () => set({ error: null }),

    loadConversations: async (projectId) => {
      set({ loadingConversations: true, error: null });
      try {
        const conversations = await ipc.listConversations(projectId);
        set({ conversations, loadingConversations: false });
      } catch (e) {
        set({ loadingConversations: false, error: ipc.describeError(e) });
      }
    },

    selectConversation: async (id) => {
      set({
        loadingMessages: true,
        error: null,
        activeConversationId: id,
        messages: [],
        streamingMessageId: null,
      });
      try {
        const [, messages] = await ipc.getConversation(id);
        // The selection could have moved on while this was in flight.
        if (get().activeConversationId !== id) return;
        set({ messages, loadingMessages: false });
        void get().loadUsage();
      } catch (e) {
        set({ loadingMessages: false, error: ipc.describeError(e) });
      }
    },

    newConversation: async (projectId) => {
      set({ error: null });
      try {
        const conversation = await ipc.createConversation(projectId);
        set((s) => ({
          conversations: [conversation, ...s.conversations],
          activeConversationId: conversation.id,
          messages: [],
          streamingMessageId: null,
          usage: null,
        }));
        return conversation;
      } catch (e) {
        set({ error: ipc.describeError(e) });
        return null;
      }
    },

    renameConversation: async (id, title) => {
      const trimmed = title.trim();
      if (!trimmed) return false;
      set({ error: null });
      try {
        await ipc.renameConversation(id, trimmed);
        set((s) => ({
          conversations: s.conversations.map((c) =>
            c.id === id ? { ...c, title: trimmed } : c,
          ),
        }));
        return true;
      } catch (e) {
        set({ error: ipc.describeError(e) });
        return false;
      }
    },

    // "Delete" archives the row rather than dropping it, matching every
    // other destructive action in this app — reversible by design, never a
    // hard delete a user cannot walk back.
    deleteConversation: async (id) => {
      set({ error: null });
      try {
        await ipc.archiveConversation(id);
        set((s) => ({
          conversations: s.conversations.filter((c) => c.id !== id),
          ...(s.activeConversationId === id
            ? { activeConversationId: null, messages: [], streamingMessageId: null, usage: null }
            : {}),
        }));
        return true;
      } catch (e) {
        set({ error: ipc.describeError(e) });
        return false;
      }
    },

    // Same reversible archive as `deleteConversation`, run over every
    // selected id — one failure still leaves the others removed rather than
    // rolling everything back, since a bulk delete is a set of independent
    // actions, not a transaction.
    deleteManyConversations: async (ids) => {
      set({ error: null });
      const results = await Promise.allSettled(ids.map((id) => ipc.archiveConversation(id)));
      const deletedIds = new Set(
        ids.filter((_, i) => results[i]?.status === "fulfilled"),
      );
      set((s) => {
        const conversations = s.conversations.filter((c) => !deletedIds.has(c.id));
        const activeConversationId =
          s.activeConversationId !== null && deletedIds.has(s.activeConversationId)
            ? null
            : s.activeConversationId;
        return activeConversationId === s.activeConversationId
          ? { conversations }
          : { conversations, activeConversationId, messages: [], streamingMessageId: null, usage: null };
      });
      const failed = results.find((r) => r.status === "rejected");
      if (failed && failed.status === "rejected") {
        set({ error: ipc.describeError(failed.reason) });
        return false;
      }
      return true;
    },

    send: async (projectId, content, attachedPaths = []) => {
      const conversationId = get().activeConversationId;
      if (conversationId === null) return;
      set({ error: null });
      try {
        const result = await ipc.sendMessage({
          conversationId,
          projectId,
          content,
          attachedPaths,
        });
        const isFirstMessage = get().messages.length === 0;
        set((s) => ({
          messages: [
            ...s.messages,
            result.userMessage,
            {
              id: result.assistantMessageId,
              conversationId,
              role: "assistant",
              content: "",
              changesetId: null,
              createdAt: new Date().toISOString(),
            },
          ],
          streamingMessageId: result.assistantMessageId,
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
            .catch((e) => set({ error: ipc.describeError(e) }));
        }
      } catch (e) {
        set({ error: ipc.describeError(e) });
      }
    },

    cancel: async () => {
      const messageId = get().streamingMessageId;
      if (messageId === null) return;
      try {
        await ipc.cancelMessage(messageId);
      } catch (e) {
        set({ error: ipc.describeError(e) });
      }
    },

    clear: () =>
      set({
        conversations: [],
        activeConversationId: null,
        messages: [],
        streamingMessageId: null,
        error: null,
      }),
  };
});

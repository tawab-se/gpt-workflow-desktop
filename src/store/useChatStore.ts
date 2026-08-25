import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { ChatMessage, Conversation } from "@/lib/ipc";

/**
 * Chat state (AGENTS.md §6/§19, phase-2-chat-and-diff.md W5).
 *
 * Event listeners are registered once, here, when the module loads — not per
 * component mount — so a `Transcript` remounting never double-subscribes and
 * a stream in flight survives a component swap (spec: "Event listeners
 * registered once in the store, not per component").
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

  loadConversations: (projectId: number) => Promise<void>;
  selectConversation: (id: number) => Promise<void>;
  newConversation: (projectId: number) => Promise<Conversation | null>;
  send: (projectId: number, content: string) => Promise<void>;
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

  // context:resolved carries only a file count in this phase; the Files tab
  // (W6) is the place that reads the full selection back via
  // `getContextSelection`. Nothing here needs to react to it yet.

  return {
    conversations: [],
    activeConversationId: null,
    messages: [],
    streamingMessageId: null,
    loadingConversations: false,
    loadingMessages: false,
    error: null,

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
        }));
        return conversation;
      } catch (e) {
        set({ error: ipc.describeError(e) });
        return null;
      }
    },

    send: async (projectId, content) => {
      const conversationId = get().activeConversationId;
      if (conversationId === null) return;
      set({ error: null });
      try {
        const result = await ipc.sendMessage({ conversationId, projectId, content });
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

import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { ContextPreview } from "@/lib/ipc";

/**
 * The context preview for the message being composed (AGENTS.md §15 "User
 * control", §17 "shown to the user before send"; phase-6 F11/W10) and the
 * message's explicitly selected context files (UX change U5/U6).
 *
 * The Composer feeds `setDraft` and the context file list; a debounced
 * `preview_context` runs full discovery on both, and the composer and
 * the Composer's token readout read the result. `unavailable` is the §15
 * failure notice: set by `context:unavailable`, cleared by the next
 * successful resolve.
 */

export const PREVIEW_DEBOUNCE_MS = 800;

interface ContextState {
  projectId: number | null;
  conversationId: number | null;
  draft: string;
  /** Project-relative files selected as context for the message being composed. */
  contextFiles: string[];
  preview: ContextPreview | null;
  previewing: boolean;
  previewError: string | null;
  unavailable: string | null;
  /** Bumped by rule changes so the tab can re-run the preview. */
  rulesVersion: number;

  setDraft: (projectId: number, conversationId: number | null, draft: string) => void;
  addContextFiles: (paths: string[]) => void;
  removeContextFile: (path: string) => void;
  clearContextFiles: () => void;
  /** Run the preview now (rule change, Retry). */
  refresh: () => Promise<void>;
  bumpRules: () => void;
  clear: () => void;
}

let timer: ReturnType<typeof setTimeout> | undefined;
let sequence = 0;

export const useContextStore = create<ContextState>()((set, get) => {
  const run = async () => {
    const { projectId, conversationId, draft, contextFiles } = get();
    if (projectId === null) return;
    const mine = ++sequence;
    set({ previewing: true, previewError: null });
    try {
      const preview = await ipc.previewContext(projectId, conversationId, draft, contextFiles);
      if (mine !== sequence) return; // a newer draft superseded this one
      set({
        preview,
        previewing: false,
        unavailable: preview.unavailable,
      });
    } catch (e) {
      if (mine !== sequence) return;
      set({ previewing: false, previewError: ipc.describeError(e) });
    }
  };

  const schedule = (delay: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => void run(), delay);
  };

  void ipc.onContextUnavailable(({ reason }) => set({ unavailable: reason }));
  void ipc.onContextResolved(() => {
    // A send resolved successfully; the notice (if any) is stale.
    set((s) => ({ unavailable: s.preview?.unavailable ?? null }));
  });

  return {
    projectId: null,
    conversationId: null,
    draft: "",
    contextFiles: [],
    preview: null,
    previewing: false,
    previewError: null,
    unavailable: null,
    rulesVersion: 0,

    setDraft: (projectId, conversationId, draft) => {
      const changedProject = get().projectId !== projectId;
      set({
        projectId,
        conversationId,
        draft,
        // Explicit context belongs to one project's message.
        contextFiles: changedProject ? [] : get().contextFiles,
      });
      schedule(changedProject ? 0 : PREVIEW_DEBOUNCE_MS);
    },

    addContextFiles: (paths) => {
      set((s) => {
        const next = s.contextFiles.slice();
        for (const path of paths) if (!next.includes(path)) next.push(path);
        return { contextFiles: next };
      });
      schedule(0);
    },

    removeContextFile: (path) => {
      set((s) => ({ contextFiles: s.contextFiles.filter((p) => p !== path) }));
      schedule(0);
    },

    clearContextFiles: () => {
      set({ contextFiles: [] });
      schedule(0);
    },

    refresh: async () => {
      clearTimeout(timer);
      await run();
    },

    bumpRules: () => {
      set((s) => ({ rulesVersion: s.rulesVersion + 1 }));
      schedule(0);
    },

    clear: () => {
      clearTimeout(timer);
      sequence += 1;
      set({
        projectId: null,
        conversationId: null,
        draft: "",
        contextFiles: [],
        preview: null,
        previewing: false,
        previewError: null,
        unavailable: null,
      });
    },
  };
});

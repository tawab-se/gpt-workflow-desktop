import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { TimelineEntry } from "@/lib/ipc";

/**
 * The project's history of applied changes, and where it currently sits.
 *
 * The whole timeline is re-read after every move rather than patching the entry
 * that changed: a move changes the state of every position after it, and which
 * single position may be re-applied next. Patching one row would leave the rest
 * describing a timeline that no longer exists.
 */

interface TimelineState {
  entries: TimelineEntry[];
  projectId: number | null;
  loading: boolean;
  /** The position a move is in flight for, so only that row shows a spinner. */
  pending: number | null;
  error: string | null;

  load: (projectId: number) => Promise<void>;
  revertTo: (position: number) => Promise<boolean>;
  reapply: (changesetId: number, position: number) => Promise<boolean>;
  clear: () => void;
}

export const useTimelineStore = create<TimelineState>()((set, get) => {
  // Registered once at module scope, like the other listeners.
  void ipc.onTimelineMoved(({ projectId }) => {
    if (get().projectId === projectId) void get().load(projectId);
  });

  // Applying a change adds a position, so the timeline is stale the moment a
  // run finishes. Without this the panel would only catch up when the user
  // switched tabs, and a change they just applied would appear to be missing.
  void ipc.onRunComplete(() => {
    const projectId = get().projectId;
    if (projectId !== null) void get().load(projectId);
  });

  return {
    entries: [],
    projectId: null,
    loading: false,
    pending: null,
    error: null,

    load: async (projectId) => {
      set({ loading: true, projectId, error: null });
      try {
        set({ entries: await ipc.projectTimeline(projectId), loading: false });
      } catch (e) {
        set({ loading: false, error: ipc.describeError(e) });
      }
    },

    revertTo: async (position) => {
      const projectId = get().projectId;
      if (projectId === null || get().pending !== null) return false;
      set({ pending: position, error: null });
      try {
        set({ entries: await ipc.revertToPosition(projectId, position) });
        return true;
      } catch (e) {
        set({ error: ipc.describeError(e) });
        return false;
      } finally {
        set({ pending: null });
      }
    },

    reapply: async (changesetId, position) => {
      const projectId = get().projectId;
      if (projectId === null || get().pending !== null) return false;
      set({ pending: position, error: null });
      try {
        set({ entries: await ipc.reapplyChangeset(projectId, changesetId) });
        return true;
      } catch (e) {
        set({ error: ipc.describeError(e) });
        return false;
      } finally {
        set({ pending: null });
      }
    },

    clear: () => set({ entries: [], projectId: null, pending: null, error: null }),
  };
});

/** Where the project currently sits: the highest active position, or 0. */
export function currentPosition(entries: TimelineEntry[]): number {
  return entries.reduce(
    (highest, entry) => (entry.active && entry.position > highest ? entry.position : highest),
    0,
  );
}

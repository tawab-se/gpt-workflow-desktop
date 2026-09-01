import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { ChangesetDiff, ChangesetView, RunStatus } from "@/lib/ipc";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * Changeset cards and the Diff tab (AGENTS.md §10, §20; phase-3 W6).
 *
 * Event listeners are registered once at module load, as in
 * `useChatStore` — a card remounting must never double-subscribe.
 *
 * `apply` and `reject` are the only two paths out of `proposed`, and
 * `apply` is called from exactly one button. Nothing here writes a file; the
 * backend's Runner does, after its checkpoint.
 */

/** What the card shows after a run ends, keyed by changeset id. */
export interface RunOutcome {
  status: RunStatus;
  message: string;
}

interface ChangesetState {
  views: Record<number, ChangesetView>;
  loading: Record<number, boolean>;
  errors: Record<number, string>;
  pendingActions: Record<number, "apply" | "reject">;
  /** Current stage name while a run is in flight, keyed by changeset id. */
  runStage: Record<number, string>;
  /** The last `run:complete` for a changeset, until the view reloads. */
  runOutcome: Record<number, RunOutcome>;

  activeDiffId: number | null;
  diff: ChangesetDiff | null;
  diffLoading: boolean;
  diffError: string | null;
  /**
   * Changesets whose Apply button this window pressed.
   *
   * A run can also finish for reasons the user did not just ask for — a repair
   * applying on its own, or a pipeline resuming — and pulling the preview open
   * then would move the interface out from under them. Only an apply they
   * initiated earns the switch. Not persisted: it describes one interaction.
   */
  wasAppliedHere: Set<number>;

  load: (id: number) => Promise<void>;
  /** Loads the diff and shows the Diff tab. */
  viewDiff: (id: number) => Promise<void>;
  /** Loads the diff without changing the panel (auto-select on proposal). */
  selectDiff: (id: number) => Promise<void>;
  apply: (id: number) => Promise<boolean>;
  reject: (id: number) => Promise<boolean>;
  clear: () => void;
}

function without<T>(record: Record<number, T>, key: number): Record<number, T> {
  if (!(key in record)) return record;
  const next = { ...record };
  delete next[key];
  return next;
}

export const useChangesetStore = create<ChangesetState>()((set, get) => {
  const loadDiff = async (id: number) => {
    set({ activeDiffId: id, diffLoading: true, diffError: null });
    try {
      const diff = await ipc.getChangesetDiff(id);
      if (get().activeDiffId !== id) return;
      set({ diff, diffLoading: false });
    } catch (e) {
      if (get().activeDiffId !== id) return;
      set({ diff: null, diffLoading: false, diffError: ipc.describeError(e) });
    }
  };

  void ipc.onChangesetProposed(({ changesetId }) => {
    void get().load(changesetId);
    void get().viewDiff(changesetId);
  });

  void ipc.onChangesetInvalid(({ changesetId }) => {
    void get().load(changesetId);
  });

  void ipc.onRunState(({ changesetId, state }) => {
    // "reverted" is an outcome, not a stage (Phase 4): refresh the view
    // and the diff, and leave the stage indicator alone.
    if (state === "reverted") {
      void get().load(changesetId);
      if (get().activeDiffId === changesetId) void loadDiff(changesetId);
      return;
    }
    set((s) => ({ runStage: { ...s.runStage, [changesetId]: state } }));
  });

  void ipc.onRunComplete(({ changesetId, status, message }) => {
    set((s) => ({
      runStage: without(s.runStage, changesetId),
      runOutcome: { ...s.runOutcome, [changesetId]: { status, message } },
    }));
    void get().load(changesetId);
    if (get().activeDiffId === changesetId) void loadDiff(changesetId);

    // Applying a change is a request to see it, so the preview opens once the
    // run finishes — the files are written by then, and a running dev server
    // has had its chance to reload. Reviewing the diff was the step before;
    // leaving it on screen afterwards shows the change the user just accepted
    // rather than its result.
    //
    // Only on success: a failed run leaves the pipeline's own error on screen,
    // which is what the user needs to read. And the preview is only opened,
    // never started — a project whose server is down shows its Start button,
    // because starting a process on the machine is the user's decision.
    if (status === "succeeded" && get().wasAppliedHere.has(changesetId)) {
      useLayoutStore.getState().openCanvas();
    }
    get().wasAppliedHere.delete(changesetId);
  });

  return {
    views: {},
    loading: {},
    errors: {},
    pendingActions: {},
    runStage: {},
    runOutcome: {},
    activeDiffId: null,
    diff: null,
    diffLoading: false,
    diffError: null,
    wasAppliedHere: new Set<number>(),

    load: async (id) => {
      set((s) => ({ loading: { ...s.loading, [id]: true }, errors: without(s.errors, id) }));
      try {
        const view = await ipc.getChangeset(id);
        set((s) => {
          // A stage indicator only means anything while a run could still be
          // working. If the reloaded changeset has settled, or its own run row
          // has stopped, the stage is stale and holding it would keep a
          // spinner up over finished work — the interface claiming progress
          // that is not happening. Reconciling here means a `run:complete`
          // that never arrived cannot strand a card indefinitely.
          const settled =
            view.changeset.status === "rejected" ||
            view.changeset.status === "superseded" ||
            view.changeset.status === "reverted" ||
            view.changeset.status === "invalid";
          const runStopped = view.run !== null && view.run.status !== "running";
          const stale = settled || runStopped;
          return {
            views: { ...s.views, [id]: view },
            loading: without(s.loading, id),
            runStage: stale ? without(s.runStage, id) : s.runStage,
          };
        });
      } catch (e) {
        set((s) => ({
          loading: without(s.loading, id),
          errors: { ...s.errors, [id]: ipc.describeError(e) },
        }));
      }
    },

    viewDiff: async (id) => {
      useLayoutStore.getState().openInspector("diff");
      await loadDiff(id);
    },

    selectDiff: loadDiff,

    apply: async (id) => {
      if (get().pendingActions[id]) return false;
      set((s) => ({
        errors: without(s.errors, id),
        runOutcome: without(s.runOutcome, id),
        pendingActions: { ...s.pendingActions, [id]: "apply" },
      }));
      try {
        get().wasAppliedHere.add(id);
        await ipc.applyChangeset(id);
        set((s) => ({ pendingActions: without(s.pendingActions, id) }));
        return true;
      } catch (e) {
        get().wasAppliedHere.delete(id);
        set((s) => ({
          errors: { ...s.errors, [id]: ipc.describeError(e) },
          pendingActions: without(s.pendingActions, id),
        }));
        return false;
      }
    },

    reject: async (id) => {
      if (get().pendingActions[id]) return false;
      set((s) => ({
        errors: without(s.errors, id),
        pendingActions: { ...s.pendingActions, [id]: "reject" },
      }));
      try {
        await ipc.rejectChangeset(id);
        await get().load(id);
        set((s) => ({ pendingActions: without(s.pendingActions, id) }));
        return true;
      } catch (e) {
        set((s) => ({
          errors: { ...s.errors, [id]: ipc.describeError(e) },
          pendingActions: without(s.pendingActions, id),
        }));
        return false;
      }
    },

    clear: () =>
      set({
        views: {},
        loading: {},
        errors: {},
        pendingActions: {},
        runStage: {},
        runOutcome: {},
        activeDiffId: null,
        diff: null,
        diffLoading: false,
        diffError: null,
        wasAppliedHere: new Set<number>(),
      }),
  };
});

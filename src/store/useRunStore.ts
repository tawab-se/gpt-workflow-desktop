import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { OutputLine, Run, RunListItem, RunStep } from "@/lib/ipc";
import { useChangesetStore } from "@/store/useChangesetStore";

/**
 * Runs, steps, streamed output, cancel, and revert (AGENTS.md §8, §11, §12,
 * §20; phase-4-revert.md W4/W5; phase-5-run-loop.md W7).
 *
 * `revert` is the only caller of `ipc.revertRun` and `cancel` the only
 * caller of `ipc.cancelRun`. Nothing here reverts on its own — section 8:
 * "never revert automatically."
 *
 * Output is bounded per step (decision E13): the last `OUTPUT_TAIL_LINES`
 * stay in memory; the full log is on disk and opened via `openPath`.
 */

export const OUTPUT_TAIL_LINES = 200;

/**
 * Phase 4 D4: Revert is offered on a terminal run that made a checkpoint
 * and has not been reverted. A run that failed at checkpoint has nothing to
 * revert to; a `running` run must finish first.
 *
 * `isLatest` is the fourth condition, and its absence was a real fault. This
 * path reverts by resetting to the run's own checkpoint, which for a Git
 * project is `reset --hard`: doing that to an older run discards every later
 * run's work with no warning, and for a snapshot project restores only the
 * files that one run touched, leaving the rest at their newest state. Neither
 * is what "revert this change" means to someone looking at an old entry.
 *
 * Reverting to an arbitrary earlier point is what the timeline is for — it
 * walks each change back through its recorded bodies instead of resetting —
 * so this guard keeps the old path to the one case it is correct for.
 */
export function canRevert(
  run: Run,
  checkpointPassed: boolean,
  isLatest = true,
): boolean {
  return (
    run.status !== "running" &&
    run.revertedAt === null &&
    checkpointPassed &&
    isLatest
  );
}

export function checkpointLabel(run: Run): string {
  return run.checkpointSha ? run.checkpointSha.slice(0, 7) : "snapshot";
}

function upsertStep(steps: RunStep[], step: RunStep): RunStep[] {
  const index = steps.findIndex((s) => s.id === step.id);
  if (index === -1) return [...steps, step];
  const next = steps.slice();
  next[index] = step;
  return next;
}

interface RunState {
  projectId: number | null;
  runs: RunListItem[];
  loading: boolean;
  error: string | null;
  /** The run id whose revert is in flight, or null. */
  reverting: number | null;
  revertError: string | null;
  /** Steps per run, kept live by `run:step`. */
  stepsByRun: Record<number, RunStep[]>;
  /** Streamed output tail per step, kept live by `run:output`. */
  outputByStep: Record<number, OutputLine[]>;
  cancelling: number | null;
  selectedRunId: number | null;

  loadRuns: (projectId: number) => Promise<void>;
  loadRun: (runId: number) => Promise<void>;
  /** Resolves true on success; the error is left in `revertError` otherwise. */
  revert: (runId: number) => Promise<boolean>;
  cancel: (runId: number) => Promise<void>;
  selectRun: (runId: number | null) => void;
  clearRevertError: () => void;
  clear: () => void;
}

export const useRunStore = create<RunState>()((set, get) => {
  const reload = () => {
    const projectId = get().projectId;
    if (projectId !== null) void get().loadRuns(projectId);
  };

  // Registered once at module load, as in the other stores.
  void ipc.onRunComplete(({ runId }) => {
    reload();
    void get().loadRun(runId);
  });
  void ipc.onRunState(({ state }) => {
    if (state === "reverted" || state === "paused") reload();
  });
  void ipc.onRunStep(({ runId, step }) => {
    set((s) => ({
      stepsByRun: {
        ...s.stepsByRun,
        [runId]: upsertStep(s.stepsByRun[runId] ?? [], step),
      },
    }));
  });
  void ipc.onRunOutput(({ stepId, lines }) => {
    set((s) => {
      const existing = s.outputByStep[stepId] ?? [];
      const merged = existing.concat(lines);
      const tail =
        merged.length > OUTPUT_TAIL_LINES ? merged.slice(merged.length - OUTPUT_TAIL_LINES) : merged;
      return { outputByStep: { ...s.outputByStep, [stepId]: tail } };
    });
  });

  return {
    projectId: null,
    runs: [],
    loading: false,
    error: null,
    reverting: null,
    revertError: null,
    stepsByRun: {},
    outputByStep: {},
    cancelling: null,
    selectedRunId: null,

    loadRuns: async (projectId) => {
      set({ projectId, loading: true, error: null });
      try {
        const runs = await ipc.listRuns(projectId);
        if (get().projectId !== projectId) return;
        set((s) => {
          const stepsByRun = { ...s.stepsByRun };
          for (const item of runs) stepsByRun[item.run.id] = item.steps;
          return { runs, loading: false, stepsByRun };
        });
      } catch (e) {
        if (get().projectId !== projectId) return;
        set({ loading: false, error: ipc.describeError(e) });
      }
    },

    loadRun: async (runId) => {
      try {
        const view = await ipc.getRun(runId);
        set((s) => ({ stepsByRun: { ...s.stepsByRun, [runId]: view.steps } }));
      } catch (e) {
        set({ error: ipc.describeError(e) });
      }
    },

    revert: async (runId) => {
      set({ reverting: runId, revertError: null });
      try {
        const run = await ipc.revertRun(runId);
        set({ reverting: null });
        reload();
        void useChangesetStore.getState().load(run.changesetId);
        return true;
      } catch (e) {
        set({ reverting: null, revertError: ipc.describeError(e) });
        return false;
      }
    },

    cancel: async (runId) => {
      set({ cancelling: runId });
      try {
        await ipc.cancelRun(runId);
      } catch (e) {
        set({ error: ipc.describeError(e) });
      } finally {
        set({ cancelling: null });
      }
    },

    selectRun: (selectedRunId) => set({ selectedRunId }),

    clearRevertError: () => set({ revertError: null }),

    clear: () =>
      set({
        projectId: null,
        runs: [],
        loading: false,
        error: null,
        reverting: null,
        revertError: null,
        stepsByRun: {},
        outputByStep: {},
        cancelling: null,
        selectedRunId: null,
      }),
  };
});

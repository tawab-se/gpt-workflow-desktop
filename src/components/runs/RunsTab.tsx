import { useEffect, useState } from "react";
import { PlayCircle, RefreshCw, Undo2 } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { RevertDialog } from "@/components/runs/RevertDialog";
import { StageTracker } from "@/components/runs/StageTracker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { formatRunCost } from "@/lib/cost";
import type { Run, RunStage, RunStatus, RunStep, StepStatus } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useActiveProject } from "@/store/useProjectStore";
import { canRevert, checkpointLabel, useRunStore } from "@/store/useRunStore";

/** The five pipeline stages as words; the latest attempt's status per stage. */
const STRIP_STAGES: RunStage[] = ["checkpoint", "apply", "build", "start", "test"];

const STRIP_COLOUR: Record<StepStatus, string> = {
  pending: "text-muted-foreground",
  running: "text-primary",
  passed: "text-success",
  failed: "text-destructive",
  skipped: "text-muted-foreground/60",
};

function StageStrip({ steps }: { steps: RunStep[] }) {
  if (steps.length === 0) return null;
  const latest = new Map<RunStage, RunStep>();
  for (const step of steps) {
    const prev = latest.get(step.stage);
    if (!prev || step.id > prev.id) latest.set(step.stage, step);
  }
  return (
    <div className="flex flex-wrap gap-x-3 font-mono text-[11px]">
      {STRIP_STAGES.map((stage) => {
        const step = latest.get(stage);
        if (!step) return null;
        return (
          <span key={stage} className={cn(STRIP_COLOUR[step.status])} title={step.status}>
            {stage} {step.status === "passed" ? "✓" : step.status === "failed" ? "✕" : step.status}
          </span>
        );
      })}
    </div>
  );
}

/**
 * The Runs side-panel tab (AGENTS.md section 20; Phase 4 D7): one row per
 * run, newest first, with the same Revert rule as the card. Cost is Phase 7
 * and the live stage tracker is Phase 5 — neither is imitated here.
 *
 * Section 20: status is a word first; the colour only reinforces it.
 */
const STATUS_BADGE: Record<RunStatus, "accent" | "success" | "destructive" | "warning" | "default"> = {
  running: "accent",
  succeeded: "success",
  failed: "destructive",
  cancelled: "default",
  budget_exceeded: "warning",
  attempts_exhausted: "warning",
};

export function RunsTab() {
  const project = useActiveProject();
  const projectId = project?.id ?? null;
  const runs = useRunStore((s) => s.runs);
  const loading = useRunStore((s) => s.loading);
  const error = useRunStore((s) => s.error);
  const loadRuns = useRunStore((s) => s.loadRuns);
  const clear = useRunStore((s) => s.clear);
  const selectedRunId = useRunStore((s) => s.selectedRunId);
  const selectRun = useRunStore((s) => s.selectRun);
  const [revertTarget, setRevertTarget] = useState<Run | null>(null);
  const latestRun = runs[0]?.run;
  const openAppReason = !project?.appUrl?.trim()
    ? "Set an App URL in Project settings to enable Open App."
    : !latestRun
      ? "Open App becomes available after the latest run succeeds."
      : latestRun.status === "running"
        ? "Open App will be available if the current run succeeds."
        : latestRun.status !== "succeeded" || latestRun.revertedAt
          ? `Open App is unavailable because the latest run is ${latestRun.revertedAt ? "reverted" : latestRun.status.replace("_", " ")}.`
          : null;

  // Radix unmounts an inactive tab, so this runs on open and on project
  // change; the store's listeners keep it fresh in between.
  useEffect(() => {
    if (projectId === null) clear();
    else void loadRuns(projectId);
  }, [projectId, loadRuns, clear]);

  if (projectId === null) {
    return <EmptyState icon={PlayCircle} title="No project selected" />;
  }

  return (
    <div className="flex h-full flex-col">
      <div className="border-border flex shrink-0 items-center gap-2 border-b px-3 py-2">
        <p className="text-muted-foreground text-ui">
          {runs.length} run{runs.length === 1 ? "" : "s"}
        </p>
        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground hover:text-foreground ml-auto h-7"
          disabled={loading}
          onClick={() => void loadRuns(projectId)}
        >
          <RefreshCw className="size-4" strokeWidth={1.5} />
          Refresh
        </Button>
      </div>
      {openAppReason && <p className="border-border text-muted-foreground border-b px-3 py-2 text-sm">{openAppReason}</p>}

      <div className="min-h-0 flex-1">
        {error ? (
          <EmptyState
            icon={PlayCircle}
            title="Runs could not be loaded"
            description={error}
            action={
              <Button size="sm" variant="outline" onClick={() => void loadRuns(projectId)}>
                Try again
              </Button>
            }
          />
        ) : loading && runs.length === 0 ? (
          <EmptyState icon={PlayCircle} title="Loading…" />
        ) : runs.length === 0 ? (
          <EmptyState
            icon={PlayCircle}
            title="No runs yet"
            description="Apply a changeset and it appears here."
          />
        ) : (
          <ScrollArea className="h-full">
            <ul className="divide-border divide-y">
              {runs.map(({ run, changesetSummary, checkpointPassed, steps }, runIndex) => (
                <li key={run.id} className="space-y-1.5 px-3 py-2.5">
                  <button type="button" className="w-full space-y-1.5 text-left" aria-expanded={selectedRunId === run.id} onClick={() => selectRun(selectedRunId === run.id ? null : run.id)}>
                  <div className="flex items-center gap-2">
                    <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
                      #{run.id}
                    </span>
                    <Badge variant={STATUS_BADGE[run.status]}>
                      {run.status.replace("_", " ")}
                    </Badge>
                    <span className="text-muted-foreground ml-auto shrink-0 font-mono text-[11px]">
                      {formatTimestamp(run.startedAt)}
                    </span>
                  </div>
                  <p className="text-foreground truncate text-ui" title={changesetSummary}>
                    {changesetSummary}
                  </p>
                  <StageStrip steps={steps} />
                  </button>
                  <div className="text-muted-foreground flex items-center gap-3 font-mono text-[11px]">
                    <span>
                      checkpoint {checkpointPassed ? checkpointLabel(run) : "—"}
                    </span>
                    <span>
                      attempts {run.attemptsUsed}/{run.attemptsLimit}
                    </span>
                    <span title="This run's model spend (§17)">{formatRunCost(run.costUsdTotal)}</span>
                    <span className="ml-auto">
                      {run.revertedAt ? (
                        <span>reverted {run.revertedAt}</span>
                      ) : canRevert(run, checkpointPassed, runIndex === 0) ? (
                        <Button
                          size="sm"
                          variant="ghost"
                          className="text-destructive hover:text-destructive h-6 px-1.5"
                          onClick={() => setRevertTarget(run)}
                        >
                          <Undo2 className="size-3.5" strokeWidth={1.5} />
                          Revert
                        </Button>
                      ) : null}
                    </span>
                  </div>
                  {selectedRunId === run.id && (
                    <div className="border-border mt-2 overflow-hidden rounded-md border">
                      <StageTracker run={{ ...run, checkpointPassed }} project={project} />
                    </div>
                  )}
                </li>
              ))}
            </ul>
          </ScrollArea>
        )}
      </div>

      <RevertDialog
        run={revertTarget}
        onOpenChange={(open) => {
          if (!open) setRevertTarget(null);
        }}
      />
    </div>
  );
}

function formatTimestamp(value: string): string {
  const parsed = new Date(value);
  return Number.isNaN(parsed.getTime()) ? value : parsed.toLocaleString();
}

import { useEffect, useMemo, useState } from "react";
import { ChevronRight, ExternalLink, FileText, Loader2, Square } from "lucide-react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { formatRunCost } from "@/lib/cost";
import { useAppReachable } from "@/hooks/useAppReachable";
import * as ipc from "@/lib/ipc";
import type { Project, RunStage, RunStep, RunSummary, StepStatus } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useRunStore } from "@/store/useRunStore";

/**
 * The live stage tracker (AGENTS.md section 20; Phase 5 decision E13):
 * one row per stage per attempt, a bounded read-only output tail, Cancel
 * while running, and Open App on success.
 *
 * Section 20: status is a word first; the colour only reinforces it.
 */

const STAGE_WORDS: Record<RunStage, string> = {
  checkpoint: "Checkpoint",
  apply: "Apply",
  build: "Build",
  start: "Start",
  test: "Test",
  repair: "Repair",
};

const STATUS_BADGE: Record<StepStatus, "accent" | "success" | "destructive" | "default"> = {
  pending: "default",
  running: "accent",
  passed: "success",
  failed: "destructive",
  skipped: "default",
};

interface StageTrackerProps {
  run: RunSummary;
  project: Project | null;
}

export function StageTracker({ run, project }: StageTrackerProps) {
  const steps = useRunStore((s) => s.stepsByRun[run.id]);
  const loadRun = useRunStore((s) => s.loadRun);
  const cancel = useRunStore((s) => s.cancel);
  const cancelling = useRunStore((s) => s.cancelling);

  useEffect(() => {
    if (!steps) void loadRun(run.id);
    // Load once per run; `run:step` keeps it fresh afterwards.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [run.id]);

  const attempts = useMemo(() => {
    const groups = new Map<number, RunStep[]>();
    for (const step of steps ?? []) {
      const list = groups.get(step.attempt);
      if (list) list.push(step);
      else groups.set(step.attempt, [step]);
    }
    return Array.from(groups.entries()).sort(([a], [b]) => a - b);
  }, [steps]);

  const running = run.status === "running";
  const appUrl = project?.appUrl?.trim() ?? "";
  const appReachable = useAppReachable(appUrl);

  return (
    <div className="border-border border-t">
      {attempts.length === 0 && (
        <p className="text-muted-foreground px-3.5 py-2 text-ui">
          {running ? "Starting…" : "No stages were recorded for this run."}
        </p>
      )}

      {attempts.map(([attempt, list]) => (
        <div key={attempt}>
          <p className="text-muted-foreground bg-muted/50 px-3.5 py-1 font-mono text-xs">
            {attempt === 0
              ? "Initial apply"
              : `Repair attempt ${attempt} of ${run.attemptsLimit}`}
          </p>
          <ul className="px-3.5 py-1">
            {list.map((step) => (
              <StepRow key={step.id} step={step} />
            ))}
          </ul>
        </div>
      ))}

      <div className="border-border flex items-center gap-2 border-t px-3.5 py-2">
        <span className="text-muted-foreground font-mono text-xs">
          attempts {run.attemptsUsed}/{run.attemptsLimit}
        </span>
        <span className="text-muted-foreground font-mono text-xs" title="This run's model spend (§17)">
          · {formatRunCost(run.costUsdTotal)}
        </span>
        <span className="ml-auto" />
        {running && (
          <Button
            size="sm"
            variant="outline"
            disabled={cancelling === run.id}
            onClick={() => void cancel(run.id)}
          >
            {cancelling === run.id ? (
              <Loader2 className="size-3.5 animate-spin" strokeWidth={1.5} />
            ) : (
              <Square className="size-3.5" strokeWidth={1.5} />
            )}
            Cancel
          </Button>
        )}
        {run.status === "succeeded" && (
          <Button
            size="sm"
            // Gated on something answering, not just on a URL being set: a
            // run that succeeded earlier says nothing about whether the server
            // is still up.
            disabled={appUrl.length === 0 || !appReachable}
            title={
              appUrl.length === 0
                ? "Set the app URL in project settings"
                : appReachable
                  ? appUrl
                  : "Start the app to open it in a browser"
            }
            onClick={() => void ipc.openAppUrl(appUrl)}
          >
            <ExternalLink className="size-3.5" strokeWidth={1.5} />
            Open App
          </Button>
        )}
      </div>
    </div>
  );
}

function StepRow({ step }: { step: RunStep }) {
  const output = useRunStore((s) => s.outputByStep[step.id]);
  const [open, setOpen] = useState<boolean | null>(null);
  const hasOutput = (output?.length ?? 0) > 0 || Boolean(step.outputExcerpt);
  const expanded = open ?? (step.status === "running" || step.status === "failed");

  return (
    <li className="border-activity-line relative border-l py-1.5 pl-4">
      <span
        className={cn(
          "bg-background border-border absolute top-3 -left-[5px] size-2.5 rounded-full border",
          step.status === "running" && "bg-primary border-primary animate-pulse",
          step.status === "passed" && "bg-success border-success",
          step.status === "failed" && "bg-destructive border-destructive",
        )}
      />
      <div className="flex items-center gap-2">
        <button
          type="button"
          onClick={() => setOpen(!expanded)}
          disabled={!hasOutput}
          className="text-muted-foreground hover:text-foreground disabled:opacity-40"
          aria-expanded={expanded}
          aria-label={`Toggle ${STAGE_WORDS[step.stage]} output`}
        >
          <ChevronRight
            className={cn("size-3.5 transition-transform", expanded && hasOutput && "rotate-90")}
            strokeWidth={1.5}
          />
        </button>
        <span className="text-foreground w-20 text-ui font-medium">{STAGE_WORDS[step.stage]}</span>
        <Badge variant={STATUS_BADGE[step.status]}>{step.status}</Badge>
        {step.status === "running" && (
          <Loader2 className="text-muted-foreground size-3.5 animate-spin" strokeWidth={1.5} />
        )}
        <span className="text-muted-foreground ml-auto font-mono text-xs">
          {step.exitCode !== null && step.exitCode !== undefined ? `exit ${step.exitCode} · ` : ""}
          {step.durationMs !== null && step.durationMs !== undefined
            ? formatDuration(step.durationMs)
            : ""}
        </span>
        {step.outputPath && (
          <Button
            size="sm"
            variant="ghost"
            className="h-6 px-1.5"
            title="Reveal the full log"
            onClick={() => void ipc.openPath(step.outputPath ?? "")}
          >
            <FileText className="size-3.5" strokeWidth={1.5} />
          </Button>
        )}
      </div>
      {step.command && (
        <p className="text-muted-foreground truncate pl-6 font-mono text-xs" title={step.command}>
          {step.command}
        </p>
      )}
      {expanded && hasOutput && (
        <pre className="border-border bg-muted text-muted-foreground mt-1.5 ml-6 max-h-56 overflow-auto rounded-md border p-2 font-mono text-xs whitespace-pre-wrap">
          {output && output.length > 0
            ? output.map((line, i) => (
                <span key={i} className={cn(line.source === "err" && "text-destructive")}>
                  {line.text}
                  {"\n"}
                </span>
              ))
            : step.outputExcerpt}
        </pre>
      )}
    </li>
  );
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)} s`;
  const m = Math.floor(s / 60);
  return `${m}m ${Math.round(s - m * 60)}s`;
}

import { useEffect, useState } from "react";
import { Gauge, RefreshCw } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { formatUsd } from "@/lib/cost";
import { getProjectUsage, getUsageByModel } from "@/lib/ipc";
import type { ModelCost, ProjectUsage } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAppStore } from "@/store/useAppStore";
import { useActiveProject } from "@/store/useProjectStore";

/**
 * The Usage rail destination: today's spend against the configured daily
 * budget (the same figure the budget guard checks — AGENTS.md §14/§17),
 * this project's all-time spend, and a per-model breakdown. Project-scoped,
 * not tied to any open conversation — unlike `UsageSummary`, which answers
 * "what did this chat cost."
 *
 * A figure that includes an unpriced call is labelled, never summed
 * silently (§17 G7) — `formatModelCost` below follows the same rule as
 * `formatCostTotal` in `lib/cost.ts`.
 */
export function UsageTab() {
  const project = useActiveProject();
  const projectId = project?.id ?? null;
  const settings = useAppStore((s) => s.settings);
  const dailyBudgetUsd = settings?.guards.dailyBudgetUsd ?? 0;

  const [usage, setUsage] = useState<ProjectUsage | null>(null);
  const [models, setModels] = useState<ModelCost[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function load(id: number) {
    setLoading(true);
    setError(null);
    try {
      const [nextUsage, nextModels] = await Promise.all([
        getProjectUsage(id),
        getUsageByModel(id),
      ]);
      setUsage(nextUsage);
      setModels(nextModels);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Usage could not be loaded.");
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    if (projectId === null) {
      setUsage(null);
      setModels([]);
      return;
    }
    void load(projectId);
  }, [projectId]);

  if (projectId === null) {
    return <EmptyState icon={Gauge} title="No project selected" />;
  }

  return (
    <div className="flex h-full flex-col">
      <div className="border-border flex shrink-0 items-center gap-2 border-b px-3 py-2">
        <p className="text-muted-foreground text-ui">Spend for {project?.name}</p>
        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground hover:text-foreground ml-auto h-7"
          disabled={loading}
          onClick={() => void load(projectId)}
        >
          <RefreshCw className="size-4" strokeWidth={1.5} />
          Refresh
        </Button>
      </div>

      <div className="min-h-0 flex-1">
        {error ? (
          <EmptyState
            icon={Gauge}
            title="Usage could not be loaded"
            description={error}
            action={
              <Button size="sm" variant="outline" onClick={() => void load(projectId)}>
                Try again
              </Button>
            }
          />
        ) : loading && !usage ? (
          <EmptyState icon={Gauge} title="Loading…" />
        ) : (
          <ScrollArea className="h-full">
            <div className="space-y-5 px-3 py-3">
              <TodaySpend spent={usage?.today.usd ?? 0} budget={dailyBudgetUsd} />
              <ProjectAllTime total={usage?.project} />
              <ModelBreakdown models={models} />
            </div>
          </ScrollArea>
        )}
      </div>
    </div>
  );
}

function TodaySpend({ spent, budget }: { spent: number; budget: number }) {
  const ratio = budget > 0 ? Math.min(spent / budget, 1) : 0;
  const percent = budget > 0 ? Math.round((spent / budget) * 100) : null;
  const state = budget <= 0 ? "none" : ratio >= 1 ? "over" : ratio >= 0.8 ? "warning" : "ok";

  return (
    <section className="space-y-2">
      <div className="flex items-baseline justify-between">
        <p className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
          Today
        </p>
        {percent !== null && (
          <span
            className={cn(
              "text-ui font-medium",
              state === "over" ? "text-destructive" : state === "warning" ? "text-warning" : "text-muted-foreground",
            )}
          >
            {percent}% of budget
          </span>
        )}
      </div>
      <div className="flex items-baseline gap-1.5">
        <span className="text-foreground text-xl font-semibold tabular-nums">{formatUsd(spent)}</span>
        {budget > 0 && (
          <span className="text-muted-foreground text-ui tabular-nums">of {formatUsd(budget)} daily budget</span>
        )}
      </div>
      {budget > 0 ? (
        <div className="bg-muted h-2 w-full overflow-hidden rounded-full">
          <div
            className={cn(
              "h-full rounded-full transition-[width]",
              state === "over" ? "bg-destructive" : state === "warning" ? "bg-warning" : "bg-primary",
            )}
            style={{ width: `${Math.max(ratio * 100, spent > 0 ? 2 : 0)}%` }}
          />
        </div>
      ) : (
        <p className="text-muted-foreground text-[11px]">
          No daily budget set — spend is tracked but not capped.
        </p>
      )}
      {state === "warning" && (
        <p className="text-warning text-[11px]">80% of today&apos;s budget is spent.</p>
      )}
      {state === "over" && (
        <p className="text-destructive text-[11px]">Today&apos;s budget is spent — new runs are blocked until it resets.</p>
      )}
    </section>
  );
}

function ProjectAllTime({ total }: { total: ProjectUsage["project"] | undefined }) {
  const usd = total?.usd ?? 0;
  const calls = total?.calls ?? 0;
  const unpriced = total?.unpricedCalls ?? 0;
  return (
    <section className="border-border flex items-center justify-between rounded-md border px-3 py-2.5">
      <div>
        <p className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
          This project, all time
        </p>
        <p className="text-foreground text-ui font-medium tabular-nums">
          {calls === 0 ? "No spend yet" : formatUsd(usd)}
        </p>
      </div>
      <p className="text-muted-foreground text-[11px] tabular-nums">
        {calls} call{calls === 1 ? "" : "s"}
        {unpriced > 0 ? ` · ${unpriced} unpriced` : ""}
      </p>
    </section>
  );
}

function ModelBreakdown({ models }: { models: ModelCost[] }) {
  if (models.length === 0) {
    return (
      <section className="space-y-2">
        <p className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
          By model
        </p>
        <p className="text-muted-foreground text-ui">No calls recorded for this project yet.</p>
      </section>
    );
  }

  return (
    <section className="space-y-2">
      <p className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
        By model
      </p>
      <ul className="divide-border border-border divide-y rounded-md border">
        {models.map((row) => (
          <li key={row.model} className="flex items-center justify-between gap-3 px-3 py-2">
            <div className="min-w-0">
              <p className="text-foreground truncate font-mono text-[12.5px]">{row.model}</p>
              <p className="text-muted-foreground text-[11px] tabular-nums">
                {row.calls} call{row.calls === 1 ? "" : "s"} · {row.promptTokens.toLocaleString()} in ·{" "}
                {row.completionTokens.toLocaleString()} out
              </p>
            </div>
            <span className="text-foreground shrink-0 text-ui font-medium tabular-nums">
              {row.calls === row.unpricedCalls ? "unpriced" : formatUsd(row.usd)}
              {row.unpricedCalls > 0 && row.calls !== row.unpricedCalls
                ? ` + ${row.unpricedCalls} unpriced`
                : ""}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

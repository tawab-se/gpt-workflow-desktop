import { useCallback, useEffect, useState } from "react";
import { Gauge, RefreshCw } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { formatUsd } from "@/lib/cost";
import { getProjectUsage, getUsageByModel, onUsageUpdated } from "@/lib/ipc";
import type { ModelCost, ProjectUsage } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAppStore } from "@/store/useAppStore";
import { useActiveProject } from "@/store/useProjectStore";

/**
 * The Usage rail destination: what this install has spent.
 *
 * Every figure here is computed locally, from the token counts the provider
 * returns on each call priced against `resources/model-prices.json`. It counts
 * every project in this install, because the key is configured once in App
 * Settings and every project bills the same account — but it cannot count
 * calls made anywhere else. The same key used on a second machine, or in a
 * script, or on the provider's own playground, spends real money this ledger
 * never sees, so these totals are a floor on account spend, not the account's
 * balance.
 *
 * That gap is not closable. Neither OpenAI nor Anthropic exposes remaining
 * credit programmatically at any privilege level, and provider-reported
 * spend-to-date needs an org-owner Admin key that can also create and delete
 * API keys and manage members — too much authority to hold for a cost
 * readout. So the labels below say "this app" and mean it, rather than
 * implying a dashboard figure they cannot reconcile with.
 *
 * A figure that includes an unpriced call is labelled, never summed
 * silently (§17 G7) — `formatModelCost` below follows the same rule as
 * `formatCostTotal` in `lib/cost.ts`.
 */
export function UsageTab({ variant = "panel" }: { variant?: "panel" | "settings" } = {}) {
  const project = useActiveProject();
  const projectId = project?.id ?? null;
  const settings = useAppStore((s) => s.settings);
  const dailyBudgetUsd = settings?.guards.dailyBudgetUsd ?? 0;

  const [usage, setUsage] = useState<ProjectUsage | null>(null);
  const [models, setModels] = useState<ModelCost[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // The account figures need no project. One is passed only so the screen can
  // also show the active project's share; without one, that panel is omitted
  // rather than the whole screen being blank.
  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [nextUsage, nextModels] = await Promise.all([
        getProjectUsage(projectId ?? 0),
        getUsageByModel(),
      ]);
      setUsage(nextUsage);
      setModels(nextModels);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Usage could not be loaded.");
    } finally {
      setLoading(false);
    }
  }, [projectId]);

  useEffect(() => {
    void load();
  }, [load]);

  // Spend changes as calls complete, and a stale total is the one thing this
  // screen must not show.
  useEffect(() => {
    const unlisten = onUsageUpdated(() => void load());
    return () => {
      void unlisten.then((off) => off());
    };
  }, [load]);

  // In the settings window the shell already scrolls and titles the section,
  // and no project is in view there, so the account figures are the whole
  // story. The inspector keeps its own header and the project's share.
  if (variant === "settings") {
    return (
      <div className="space-y-4">
        <div className="flex items-center gap-2">
          <p className="text-muted-foreground text-xs">
            Every project in this app. The budget guards use these figures.
          </p>
          <Button
            variant="ghost"
            size="sm"
            className="text-muted-foreground hover:text-foreground ml-auto h-7"
            disabled={loading}
            onClick={() => void load()}
          >
            <RefreshCw className={cn("size-4", loading && "animate-spin")} strokeWidth={1.5} />
            {loading ? "Refreshing…" : "Refresh"}
          </Button>
        </div>
        {error ? (
          <p role="alert" className="text-destructive text-xs">
            {error}
          </p>
        ) : (
          <>
            <TodaySpend spent={usage?.today.usd ?? 0} budget={dailyBudgetUsd} />
            <AccountAllTime total={usage?.account} />
            <ModelBreakdown models={models} />
          </>
        )}
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col">
      <div className="border-border flex shrink-0 items-center gap-2 border-b px-3 py-2">
        <p className="text-muted-foreground text-ui">Spend from this app</p>
        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground hover:text-foreground ml-auto h-7"
          disabled={loading}
          onClick={() => void load()}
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
              <Button size="sm" variant="outline" onClick={() => void load()}>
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
              <AccountAllTime total={usage?.account} />
              {project && <ProjectShare name={project.name} total={usage?.project} />}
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

/**
 * The all-time total for this install, with the one caveat that makes it
 * readable: it counts this app's calls only. Without that line, a user who
 * runs the same key elsewhere sees a number lower than their provider
 * dashboard and reasonably concludes the app is miscounting.
 */
function AccountAllTime({ total }: { total: ProjectUsage["account"] | undefined }) {
  const usd = total?.usd ?? 0;
  const calls = total?.calls ?? 0;
  const unpriced = total?.unpricedCalls ?? 0;
  return (
    <section className="border-border space-y-1.5 rounded-md border px-3 py-2.5">
      <div className="flex items-center justify-between">
        <div>
          <p className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
            All time, every project in this app
          </p>
          <p className="text-foreground text-ui font-medium tabular-nums">
            {calls === 0 ? "No spend yet" : formatUsd(usd)}
          </p>
        </div>
        <p className="text-muted-foreground text-[11px] tabular-nums">
          {calls} call{calls === 1 ? "" : "s"}
          {unpriced > 0 ? ` · ${unpriced} unpriced` : ""}
        </p>
      </div>
      <p className="text-muted-foreground text-[11px]">
        Counted from this app&apos;s own calls. Using the same key on another
        machine, or outside this app, spends more than is shown here — check
        your provider&apos;s dashboard for the account total and remaining
        credit.
      </p>
    </section>
  );
}

/** The active project's share of the account total. */
function ProjectShare({
  name,
  total,
}: {
  name: string;
  total: ProjectUsage["project"] | undefined;
}) {
  const usd = total?.usd ?? 0;
  const calls = total?.calls ?? 0;
  const unpriced = total?.unpricedCalls ?? 0;
  return (
    <section className="border-border flex items-center justify-between rounded-md border px-3 py-2.5">
      <div className="min-w-0">
        <p className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
          Of that, {name}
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
        <p className="text-muted-foreground text-ui">No calls recorded yet.</p>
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

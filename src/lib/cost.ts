import type { CostTotal } from "@/lib/ipc";

/**
 * Cost formatting (AGENTS.md §17; Phase 7 G7). A figure that includes any
 * unpriced call is labelled, never summed silently — a partial total
 * presented as a total is a wrong number.
 */

export function formatUsd(usd: number): string {
  if (usd >= 1) return `$${usd.toFixed(2)}`;
  return `$${usd.toFixed(4)}`;
}

/** `$0.0123`, `$0.0123 + 2 unpriced`, or `unpriced` when nothing priced. */
export function formatCostTotal(total: CostTotal | null | undefined): string {
  if (!total || total.calls === 0) return "$0.0000";
  if (total.unpricedCalls === total.calls) return "unpriced";
  const base = formatUsd(total.usd);
  return total.unpricedCalls > 0 ? `${base} + ${total.unpricedCalls} unpriced` : base;
}

/** A run's stored total, which cannot know about unpriced calls on its own. */
export function formatRunCost(usd: number, unpricedCalls = 0): string {
  if (unpricedCalls > 0 && usd === 0) return "unpriced";
  const base = formatUsd(usd);
  return unpricedCalls > 0 ? `${base} + ${unpricedCalls} unpriced` : base;
}

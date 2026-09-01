import { useEffect, useState } from "react";
import { History, Loader2, RotateCcw, Undo2 } from "lucide-react";

import { ConfirmDeleteDialog } from "@/components/layout/ConfirmDeleteDialog";
import { EmptyState } from "@/components/layout/EmptyState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { TimelineEntry } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useActiveProject } from "@/store/useProjectStore";
import { currentPosition, useTimelineStore } from "@/store/useTimelineStore";

/**
 * Every change applied to this project, and a way back to any of them.
 *
 * The two directions are deliberately not symmetrical, and the interface says
 * so rather than leaving the user to discover it. Reverting offers every
 * earlier position at once. Coming forward offers exactly one — the next — so
 * a change is only ever replayed onto the tree it was originally written
 * against. Anything further along is shown greyed with its position, so the
 * path forward is visible even while only one step of it is available.
 */
export function TimelinePanel() {
  const project = useActiveProject();
  const projectId = project?.id ?? null;

  const entries = useTimelineStore((s) => s.entries);
  const loading = useTimelineStore((s) => s.loading);
  const pending = useTimelineStore((s) => s.pending);
  const error = useTimelineStore((s) => s.error);
  const load = useTimelineStore((s) => s.load);
  const revertTo = useTimelineStore((s) => s.revertTo);
  const reapply = useTimelineStore((s) => s.reapply);
  const clear = useTimelineStore((s) => s.clear);

  // Two confirmations, because the two actions undo different amounts: one
  // keeps the change it names, the other undoes it as well.
  const [confirming, setConfirming] = useState<TimelineEntry | null>(null);
  const [undoing, setUndoing] = useState<TimelineEntry | null>(null);

  useEffect(() => {
    if (projectId === null) {
      clear();
      return;
    }
    void load(projectId);
  }, [projectId, load, clear]);

  if (projectId === null) {
    return (
      <EmptyState
        icon={History}
        title="No project selected"
        description="Choose a project to see the changes applied to it."
      />
    );
  }

  if (loading && entries.length === 0) {
    return <EmptyState icon={History} title="Loading…" />;
  }

  if (entries.length === 0) {
    return (
      <EmptyState
        icon={History}
        title="No changes applied yet"
        description="Apply a proposed change and it appears here, with a way back to this point."
      />
    );
  }

  const here = currentPosition(entries);

  return (
    <div className="flex h-full flex-col">
      <div className="border-border flex shrink-0 items-center gap-2 border-b px-3 py-2">
        <p className="text-muted-foreground text-ui">
          {here === 0
            ? "Every change is undone"
            : `${here} of ${entries.length} change${entries.length === 1 ? "" : "s"} applied`}
        </p>
        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground hover:text-foreground ml-auto h-7"
          disabled={loading || pending !== null}
          onClick={() => void load(projectId)}
        >
          Refresh
        </Button>
      </div>

      {error && (
        <p role="alert" className="text-destructive border-border border-b px-3 py-2 text-xs">
          {error}
        </p>
      )}

      <div className="min-h-0 flex-1">
        <ScrollArea className="h-full">
          <ul className="divide-border divide-y">
            {/* Newest first: the most recent change is what a user looks for. */}
            {[...entries].reverse().map((entry) => (
              <TimelineRow
                key={entry.changesetId}
                entry={entry}
                busy={pending === entry.position}
                anyPending={pending !== null}
                onRevert={() => setConfirming(entry)}
                onUndo={() => setUndoing(entry)}
                onReapply={() => void reapply(entry.changesetId, entry.position)}
              />
            ))}
          </ul>
        </ScrollArea>
      </div>

      {/*
        Reverting overwrites files, so it asks first — the same rule the old
        revert followed. Re-applying is not confirmed: it restores a change the
        user already approved once, and refuses rather than overwriting if a
        file has since been edited by hand.
      */}
      <ConfirmDeleteDialog
        open={confirming !== null}
        title={`Undo everything after change ${confirming?.position ?? 0}?`}
        description={
          confirming
            ? `The project returns to how it was after “${confirming.summary}”. ` +
              `${entries.filter((e) => e.active && e.position > confirming.position).length} ` +
              "later change" +
              (entries.filter((e) => e.active && e.position > confirming.position).length === 1
                ? " is"
                : "s are") +
              " undone, and can be re-applied one at a time afterwards."
            : ""
        }
        confirmLabel="Revert"
        busy={pending !== null}
        onCancel={() => setConfirming(null)}
        onConfirm={() => {
          const target = confirming;
          setConfirming(null);
          if (target) void revertTo(target.position);
        }}
      />

      <ConfirmDeleteDialog
        open={undoing !== null}
        title="Undo this change?"
        description={
          undoing
            ? `“${undoing.summary}” is undone, along with any change after it. ` +
              "They can be re-applied one at a time afterwards, in order."
            : ""
        }
        confirmLabel="Undo"
        busy={pending !== null}
        onCancel={() => setUndoing(null)}
        onConfirm={() => {
          const target = undoing;
          setUndoing(null);
          // Undoing a change means returning to the position before it.
          if (target) void revertTo(target.position - 1);
        }}
      />
    </div>
  );
}

function TimelineRow({
  entry,
  busy,
  anyPending,
  onRevert,
  onUndo,
  onReapply,
}: {
  entry: TimelineEntry;
  busy: boolean;
  anyPending: boolean;
  onRevert: () => void;
  onUndo: () => void;
  onReapply: () => void;
}) {
  return (
    <li className={cn("px-3 py-2.5", !entry.active && "opacity-60")}>
      <div className="flex items-start gap-2">
        <span className="text-muted-foreground mt-0.5 shrink-0 font-mono text-[11px]">
          {entry.position}
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-foreground text-ui">{entry.summary}</p>
          <div className="mt-1 flex items-center gap-2">
            <Badge variant={entry.active ? "success" : "default"}>
              {entry.active ? "Applied" : "Undone"}
            </Badge>
            {entry.appliedAt && (
              <span className="text-muted-foreground font-mono text-[10px]">
                {entry.appliedAt.slice(0, 16).replace("T", " ")}
              </span>
            )}
          </div>
          {entry.blockedReason && (
            <p className="text-muted-foreground mt-1 text-[11px]">{entry.blockedReason}</p>
          )}
          {/*
            A change from before the app recorded file contents has no bodies
            to walk, so neither button appears. Saying so is the difference
            between an explained limit and a row that looks broken.
          */}
          {entry.active && !entry.canRevertTo && !entry.canUndoThis && (
            <p className="text-muted-foreground mt-1 text-[11px]">
              Applied before this app recorded file contents, so it cannot be
              undone from here.
            </p>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {busy && <Loader2 className="text-primary size-3.5 animate-spin" />}
          {entry.canRevertTo && (
            <Button
              size="sm"
              variant="ghost"
              className="text-destructive hover:text-destructive h-6 px-1.5"
              disabled={anyPending}
              onClick={onRevert}
            >
              <Undo2 className="size-3.5" strokeWidth={1.5} />
              Revert to here
            </Button>
          )}
          {/*
            The newest change has nothing after it, so "revert to here" would
            do nothing — undoing the change itself is the useful action, and
            without it the most recent change could not be undone at all.
          */}
          {!entry.canRevertTo && entry.canUndoThis && (
            <Button
              size="sm"
              variant="ghost"
              className="text-destructive hover:text-destructive h-6 px-1.5"
              disabled={anyPending}
              onClick={onUndo}
            >
              <Undo2 className="size-3.5" strokeWidth={1.5} />
              Undo this
            </Button>
          )}
          {entry.canReapply && (
            <Button size="sm" variant="outline" className="h-6 px-1.5" disabled={anyPending} onClick={onReapply}>
              <RotateCcw className="size-3.5" strokeWidth={1.5} />
              Re-apply
            </Button>
          )}
        </div>
      </div>
    </li>
  );
}

import { useEffect, useState } from "react";
import { Check, FileDiff, Loader2, RotateCcw, Undo2, X } from "lucide-react";

import { ConfirmDeleteDialog } from "@/components/layout/ConfirmDeleteDialog";
import { StageTracker } from "@/components/runs/StageTracker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import type {
  ChangesetFile,
  ChangesetStatus,
  EditOp,
  RunSummary,
  ValidationStatus,
} from "@/lib/ipc";
import * as ipc from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useChangesetStore } from "@/store/useChangesetStore";
import { useActiveProject } from "@/store/useProjectStore";
import { checkpointLabel } from "@/store/useRunStore";
import { useTimelineStore } from "@/store/useTimelineStore";

/**
 * The proposed-changeset card inside the transcript (AGENTS.md section 20;
 * phase-3 W6). Summary, file list with per-file counts, and the three
 * actions. Apply is one click (decision C10) — the line beneath it says
 * what happens first, so committing the user's dirty tree is no surprise.
 *
 * Section 20: status is never colour alone — every badge is a word.
 */

const STATUS_META: Record<
  ChangesetStatus,
  { label: string; badge: "accent" | "success" | "default" | "destructive" }
> = {
  proposed: { label: "Proposed", badge: "accent" },
  applied: { label: "Applied", badge: "success" },
  rejected: { label: "Rejected", badge: "default" },
  superseded: { label: "Superseded", badge: "default" },
  invalid: { label: "Invalid", badge: "destructive" },
  reverted: { label: "Reverted", badge: "default" },
  reapplied: { label: "Re-applied", badge: "success" },
};

/** Same letters and colours as the Diff tab's file list. */
const OP_META: Record<EditOp, { letter: string; label: string; badge: "success" | "accent" | "destructive" }> = {
  create: { letter: "A", label: "Added", badge: "success" },
  replace: { letter: "M", label: "Modified", badge: "accent" },
  patch: { letter: "M", label: "Modified", badge: "accent" },
  delete: { letter: "D", label: "Deleted", badge: "destructive" },
};

const VALIDATION_WORDS: Record<ValidationStatus, string | null> = {
  valid: null,
  no_match: "no match",
  ambiguous_match: "matched more than once",
  path_escape: "escapes project root",
  file_missing: "file missing",
  file_exists: "file exists",
};

const STAGE_WORDS: Record<string, string> = {
  running: "Starting…",
  checkpoint: "Checkpointing…",
  apply: "Applying…",
  build: "Building…",
  start: "Starting the app…",
  test: "Testing…",
  repair: "Asking for a repair…",
  paused: "Waiting for you to confirm the repair.",
};

interface ChangesetCardProps {
  changesetId: number;
}

export function ChangesetCard({ changesetId }: ChangesetCardProps) {
  const project = useActiveProject();
  const view = useChangesetStore((s) => s.views[changesetId]);
  const loading = useChangesetStore((s) => s.loading[changesetId] ?? false);
  const error = useChangesetStore((s) => s.errors[changesetId]);
  const pendingAction = useChangesetStore((s) => s.pendingActions[changesetId]);
  const runStage = useChangesetStore((s) => s.runStage[changesetId]);
  const runOutcome = useChangesetStore((s) => s.runOutcome[changesetId]);
  const load = useChangesetStore((s) => s.load);
  const viewDiff = useChangesetStore((s) => s.viewDiff);
  const apply = useChangesetStore((s) => s.apply);
  const reject = useChangesetStore((s) => s.reject);
  const [missingDeps, setMissingDeps] = useState<ipc.MissingDependency[]>([]);
  const [undoOpen, setUndoOpen] = useState(false);

  // This card's place on the project's timeline, and what may be done to it.
  // Read from the timeline rather than the run, because a run knows only its
  // own checkpoint while the timeline knows where the project actually sits.
  const timelineEntry = useTimelineStore((s) =>
    s.entries.find((entry) => entry.changesetId === changesetId),
  );
  const timelineBusy = useTimelineStore((s) => s.pending !== null);
  const revertTo = useTimelineStore((s) => s.revertTo);
  const reapply = useTimelineStore((s) => s.reapply);
  const timelinePosition = timelineEntry?.position ?? null;
  const canReapplyThis = timelineEntry?.canReapply ?? false;
  const laterActive = useTimelineStore((s) =>
    timelinePosition === null
      ? 0
      : s.entries.filter((entry) => entry.active && entry.position > timelinePosition).length,
  );
  const undoDescription =
    laterActive === 0
      ? "The files this change wrote go back to how they were. You can re-apply it afterwards."
      : `This change and the ${laterActive} after it are undone, oldest kept intact. ` +
        "They can be re-applied one at a time afterwards, in order.";

  useEffect(() => {
    if (!view && !loading) void load(changesetId);
    // Load once per id; the store's listeners keep it fresh afterwards.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [changesetId]);

  // A proposal that adds a package nobody publishes applies cleanly and then
  // fails in the user's terminal on `npm install`, where one bad name blocks
  // every real dependency beside it. Checking the registry needs the network,
  // so it runs after the card is on screen and only for a proposal that
  // actually writes a manifest — the warning arrives a moment later rather
  // than delaying the diff.
  const touchesManifest = view?.files.some((file) =>
    file.path.endsWith("package.json"),
  );
  useEffect(() => {
    if (!touchesManifest) {
      setMissingDeps([]);
      return;
    }
    let live = true;
    void ipc
      .changesetMissingDependencies(changesetId)
      .then((found) => live && setMissingDeps(found))
      .catch(() => live && setMissingDeps([]));
    return () => {
      live = false;
    };
  }, [changesetId, touchesManifest]);

  if (!view) {
    return (
      <div className="border-border bg-card text-muted-foreground rounded-lg border px-3.5 py-3 text-ui">
        {error ? `The proposed change could not be loaded: ${error}` : "Loading proposed change…"}
      </div>
    );
  }

  const { changeset, files, reasons, parseFailed } = view;
  const status = STATUS_META[changeset.status];
  // Running: the run row says so, or a `run:state` arrived before the view
  // reloaded with the row.
  //
  // A changeset that has reached a terminal status is never running, whatever
  // the stage indicator still says. Without that guard a missed or
  // misaddressed `run:complete` left this card spinning "Applying…" forever —
  // indistinguishable from work in progress, and the one state the interface
  // must never fake.
  //
  // `applied` is deliberately not here: it is set the moment the write lands,
  // before BUILD and START run, so a card whose changeset is applied may still
  // have real pipeline work to report.
  const settled =
    changeset.status === "rejected" ||
    changeset.status === "superseded" ||
    changeset.status === "reverted" ||
    changeset.status === "invalid";
  const running =
    !settled &&
    (view.run?.status === "running" || (runStage !== undefined && !view.run));
  const proposed = changeset.status === "proposed";
  const isRepair = changeset.origin === "repair" && changeset.runId !== null;
  const invalidFiles = files.filter((f) => f.validationStatus !== "valid");
  const additions = files.reduce((total, file) => total + file.additions, 0);
  const deletions = files.reduce((total, file) => total + file.deletions, 0);

  return (
    <div className="border-border bg-card overflow-hidden rounded-lg border">
      <div className="border-border flex items-start gap-3 border-b px-4 py-3">
        <span className="bg-primary/10 text-primary grid size-7 shrink-0 place-items-center rounded-md">
          <FileDiff className="size-4" strokeWidth={1.5} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <p className="text-foreground text-ui font-semibold">
              {changeset.status === "proposed" ? "Proposed changes" : changeset.status === "invalid" ? "Invalid proposal" : `${status.label} changes`}
            </p>
            <Badge variant={status.badge}>{status.label}</Badge>
          </div>
          <p className="text-muted-foreground mt-0.5 truncate text-xs">
            {parseFailed ? "The model's changeset could not be read" : changeset.summary}
          </p>
        </div>
        {files.length > 0 && (
          <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
            {files.length} file{files.length === 1 ? "" : "s"} · <span className="text-success">+{additions}</span> <span className="text-destructive">-{deletions}</span>
          </span>
        )}
      </div>

      {files.length > 0 && (
        <ul className="divide-border divide-y">
          {files.map((file) => (
            <FileRow key={`${file.path}-${file.op}`} file={file} />
          ))}
        </ul>
      )}

      {(reasons.length > 0 || parseFailed) && changeset.status === "invalid" && (
        <div className="border-border text-destructive border-t px-3.5 py-2.5 text-ui">
          <p className="font-medium">
            {parseFailed
              ? "The model's structured output did not match the changeset format."
              : invalidFiles.length > 0
                ? "This changeset cannot be applied:"
                : "This changeset is invalid:"}
          </p>
          {!parseFailed && (
            <ul className="mt-1 list-disc space-y-0.5 pl-5 font-mono text-[11px]">
              {reasons.map((reason) => (
                <li key={reason}>{reason}</li>
              ))}
            </ul>
          )}
        </div>
      )}

      {changeset.status === "invalid" && view.run && (
        <p className="text-muted-foreground border-border border-t px-3.5 py-2 text-ui">
          Apply was attempted; nothing was written to the project.
        </p>
      )}

      {view.run && <StageTracker run={view.run} project={project} />}

      <div className="border-border border-t px-3.5 py-2.5">
        {/*
          Shown for any status, not only `proposed`: an applied changeset has
          the same broken manifest sitting on disk, and that is exactly when
          the user goes to run the install.
        */}
        {missingDeps.length > 0 && (
          <div
            role="alert"
            className="border-warning/40 bg-warning/10 mb-2.5 rounded-md border px-3 py-2"
          >
            <p className="text-foreground text-xs font-medium">
              {missingDeps.length === 1
                ? "One dependency is not published under that name"
                : `${missingDeps.length} dependencies are not published under those names`}
            </p>
            <ul className="mt-1 space-y-0.5">
              {missingDeps.map((dep) => (
                <li key={`${dep.path}:${dep.name}`} className="text-muted-foreground text-xs">
                  <code className="text-foreground font-mono">{dep.name}</code>
                  {dep.suggestion ? (
                    <>
                      {" — did you mean "}
                      <code className="text-foreground font-mono">{dep.suggestion}</code>?
                    </>
                  ) : (
                    " does not exist on the npm registry"
                  )}
                </li>
              ))}
            </ul>
            <p className="text-muted-foreground mt-1.5 text-[11px]">
              Installing will fail with a 404 until this is corrected, and one
              wrong name stops every other dependency from installing too.
            </p>
          </div>
        )}
        {proposed && !running && (
          <>
            <div className="flex items-center gap-2">
              <Button
                size="sm"
                variant="outline"
                disabled={pendingAction !== undefined}
                onClick={() => void viewDiff(changeset.id)}
              >
                <FileDiff className="size-4" strokeWidth={1.5} />
                Review changes
              </Button>
              <Button size="sm" disabled={pendingAction !== undefined} onClick={() => void apply(changeset.id)}>
                <Check className="size-4" strokeWidth={1.5} />
                {pendingAction === "apply" ? "Starting run…" : "Apply"}
              </Button>
              <Button size="sm" variant="ghost" disabled={pendingAction !== undefined} onClick={() => void reject(changeset.id)}>
                <X className="size-4" strokeWidth={1.5} />
                {pendingAction === "reject"
                  ? "Rejecting…"
                  : isRepair
                    ? "Reject and stop run"
                    : "Reject"}
              </Button>
            </div>
            <p className="text-muted-foreground mt-2 text-xs">
              {isRepair
                ? `Apply continues run #${changeset.runId} from the failed stage. Rejecting stops the run; its original checkpoint remains available.`
                : project?.isGit
                  ? "Apply creates a Git checkpoint commit first."
                  : "Apply snapshots the touched files first."}
            </p>
          </>
        )}

        {running && !view.run && (
          <div className="text-muted-foreground flex items-center gap-2 text-ui">
            <Loader2 className="size-4 animate-spin" strokeWidth={1.5} />
            {(runStage && STAGE_WORDS[runStage]) ?? `${runStage ?? "Starting"}…`}
          </div>
        )}
        {running && view.run && (
          <p className="text-muted-foreground text-ui">
            {(runStage && STAGE_WORDS[runStage]) ?? "Running…"}
          </p>
        )}

        {!proposed && !running && (
          <div className="flex items-center gap-2">
            <p
              className={cn(
                "min-w-0 flex-1 text-ui",
                runOutcome?.status === "failed" && !view.run?.revertedAt
                  ? "text-destructive"
                  : "text-muted-foreground",
              )}
            >
              {outcomeLine(changeset.status, files.length, view.run, runOutcome?.message)}
            </p>
            {/*
              Undoing goes through the timeline, not the run's own checkpoint.
              The old path reset to the checkpoint of one run, which silently
              discarded every later change when used on anything but the most
              recent — the timeline walks each change back through its recorded
              bodies instead, and what it undoes can be re-applied afterwards.

              Reverting *this* change means returning to the position before
              it, which is why the target is one less than its own.
            */}
            {timelineEntry?.canUndoThis && timelinePosition !== null && (
              <Button
                size="sm"
                variant="ghost"
                className="text-destructive hover:text-destructive shrink-0"
                onClick={() => setUndoOpen(true)}
              >
                <Undo2 className="size-4" strokeWidth={1.5} />
                Undo this change
              </Button>
            )}
            {canReapplyThis && (
              <Button
                size="sm"
                variant="outline"
                className="shrink-0"
                disabled={timelineBusy}
                onClick={() => void reapply(changeset.id, timelinePosition ?? 0)}
              >
                <RotateCcw className="size-4" strokeWidth={1.5} />
                {timelineBusy ? "Re-applying…" : "Re-apply"}
              </Button>
            )}
            {changeset.status !== "invalid" && (
              <Button
                size="sm"
                variant="ghost"
                className="shrink-0"
                onClick={() => void viewDiff(changeset.id)}
              >
                <FileDiff className="size-4" strokeWidth={1.5} />
                View diff
              </Button>
            )}
          </div>
        )}

        {/*
          Undoing overwrites files, so it asks first. The count comes from the
          timeline: undoing an older change necessarily undoes everything after
          it, and saying how many is the difference between an informed
          confirmation and a surprise.
        */}
        <ConfirmDeleteDialog
          open={undoOpen}
          title="Undo this change?"
          description={undoDescription}
          confirmLabel="Undo"
          busy={timelineBusy}
          onCancel={() => setUndoOpen(false)}
          onConfirm={() => {
            setUndoOpen(false);
            if (timelinePosition !== null) void revertTo(timelinePosition - 1);
          }}
        />

        {error && <p className="text-destructive mt-2 text-ui">{error}</p>}
      </div>
    </div>
  );
}

function outcomeLine(
  status: ChangesetStatus,
  fileCount: number,
  run: RunSummary | null,
  runMessage: string | undefined,
): string {
  if (run?.revertedAt) {
    return run.checkpointSha
      ? `Reverted to checkpoint ${checkpointLabel(run)}.`
      : "Reverted from the file snapshot.";
  }
  if (runMessage) return runMessage;
  switch (status) {
    case "applied":
      return `Applied · ${fileCount} file${fileCount === 1 ? "" : "s"}`;
    case "rejected":
      return "Rejected — nothing was written.";
    case "superseded":
      return "Superseded by a newer proposal.";
    case "invalid":
      return "Not applied.";
    case "reverted":
      return "Reverted — the files are back at the checkpoint.";
    default:
      return "";
  }
}

function FileRow({ file }: { file: ChangesetFile }) {
  const meta = OP_META[file.op];
  const problem = VALIDATION_WORDS[file.validationStatus];
  return (
    <li className="flex items-center gap-2 px-3.5 py-1.5">
      <Badge variant={meta.badge} className="shrink-0" title={meta.label}>
        {meta.letter}
      </Badge>
      <span className="text-foreground min-w-0 flex-1 truncate font-mono text-ui">
        {file.path}
      </span>
      {problem ? (
        <span className="text-destructive shrink-0 font-mono text-[11px]">{problem}</span>
      ) : (
        <span className="shrink-0 font-mono text-[11px]">
          <span className="text-success">+{file.additions}</span>{" "}
          <span className="text-destructive">-{file.deletions}</span>
        </span>
      )}
    </li>
  );
}

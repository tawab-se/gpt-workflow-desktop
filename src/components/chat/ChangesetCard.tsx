import { useEffect, useState } from "react";
import { Check, FileDiff, Loader2, Undo2, X } from "lucide-react";

import { RevertDialog } from "@/components/runs/RevertDialog";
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
import { cn } from "@/lib/utils";
import { useChangesetStore } from "@/store/useChangesetStore";
import { useActiveProject } from "@/store/useProjectStore";
import { canRevert, checkpointLabel } from "@/store/useRunStore";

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
  const runStage = useChangesetStore((s) => s.runStage[changesetId]);
  const runOutcome = useChangesetStore((s) => s.runOutcome[changesetId]);
  const load = useChangesetStore((s) => s.load);
  const viewDiff = useChangesetStore((s) => s.viewDiff);
  const apply = useChangesetStore((s) => s.apply);
  const reject = useChangesetStore((s) => s.reject);
  const [revertOpen, setRevertOpen] = useState(false);

  useEffect(() => {
    if (!view && !loading) void load(changesetId);
    // Load once per id; the store's listeners keep it fresh afterwards.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [changesetId]);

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
  const running = view.run?.status === "running" || (runStage !== undefined && !view.run);
  const proposed = changeset.status === "proposed";
  const isRepair = changeset.origin === "repair" && changeset.runId !== null;
  const invalidFiles = files.filter((f) => f.validationStatus !== "valid");

  return (
    <div className="border-border bg-card rounded-lg border">
      <div className="border-border flex items-center gap-2 border-b px-3.5 py-2.5">
        <FileDiff className="text-muted-foreground size-4 shrink-0" strokeWidth={1.5} />
        <p className="text-foreground min-w-0 flex-1 truncate text-ui font-medium">
          {parseFailed ? "The model's changeset could not be read" : changeset.summary}
        </p>
        <Badge variant={status.badge}>{status.label}</Badge>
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
        {proposed && !running && (
          <>
            <div className="flex items-center gap-2">
              <Button size="sm" onClick={() => void apply(changeset.id)}>
                <Check className="size-4" strokeWidth={1.5} />
                Apply
              </Button>
              <Button size="sm" variant="ghost" onClick={() => void reject(changeset.id)}>
                <X className="size-4" strokeWidth={1.5} />
                Reject
              </Button>
              <Button
                size="sm"
                variant="ghost"
                className="ml-auto"
                onClick={() => void viewDiff(changeset.id)}
              >
                <FileDiff className="size-4" strokeWidth={1.5} />
                View diff
              </Button>
            </div>
            <p className="text-muted-foreground mt-2 text-[11px]">
              {isRepair
                ? `Apply continues run #${changeset.runId} from the failed stage — the run's original checkpoint stays the rollback target.`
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
            {view.run && canRevert(view.run, view.run.checkpointPassed) && (
              <Button
                size="sm"
                variant="ghost"
                className="text-destructive hover:text-destructive shrink-0"
                onClick={() => setRevertOpen(true)}
              >
                <Undo2 className="size-4" strokeWidth={1.5} />
                Revert to checkpoint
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

        <RevertDialog run={revertOpen ? (view.run ?? null) : null} onOpenChange={setRevertOpen} />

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

import { Loader2, Undo2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { Run } from "@/lib/ipc";
import { checkpointLabel, useRunStore } from "@/store/useRunStore";

/**
 * The section 11 confirmation (Phase 4 D5). The only path to `revertRun`.
 * Names the checkpoint and says, plainly, that work done since it will be
 * lost — Apply is one click so this one can carry the weight.
 */
interface RevertDialogProps {
  run: Run | null;
  onOpenChange: (open: boolean) => void;
}

export function RevertDialog({ run, onOpenChange }: RevertDialogProps) {
  const reverting = useRunStore((s) => s.reverting);
  const revertError = useRunStore((s) => s.revertError);
  const revert = useRunStore((s) => s.revert);
  const clearRevertError = useRunStore((s) => s.clearRevertError);

  const busy = run !== null && reverting === run.id;
  const target = run?.checkpointSha
    ? `Git commit ${checkpointLabel(run)}`
    : "the file snapshot taken before this run";

  const close = (open: boolean) => {
    if (busy) return;
    if (!open) clearRevertError();
    onOpenChange(open);
  };

  return (
    <Dialog open={run !== null} onOpenChange={close}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>Revert to checkpoint?</DialogTitle>
          <DialogDescription>
            Your files go back to {target}. Every change since that checkpoint is lost,
            including anything you edited by hand, and this cannot be undone. A running
            dev server picks the restored files up on its own.
          </DialogDescription>
        </DialogHeader>

        {revertError && <p className="text-destructive text-ui">{revertError}</p>}

        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => close(false)}>
            Cancel
          </Button>
          <Button
            variant="destructive"
            size="sm"
            disabled={busy || run === null}
            onClick={() => {
              if (run === null) return;
              void revert(run.id).then((ok) => {
                if (ok) onOpenChange(false);
              });
            }}
          >
            {busy ? (
              <Loader2 className="size-4 animate-spin" strokeWidth={1.5} />
            ) : (
              <Undo2 className="size-4" strokeWidth={1.5} />
            )}
            Revert
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

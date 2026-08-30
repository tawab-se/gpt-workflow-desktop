import { FolderPlus, GitBranch, Loader2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { useProjectStore } from "@/store/useProjectStore";

export function ImportProjectDialog() {
  const pending = useProjectStore((state) => state.pendingImport);
  const importing = useProjectStore((state) => state.importing);
  const error = useProjectStore((state) => state.error);
  const confirmImport = useProjectStore((state) => state.confirmImport);
  const cancelImport = useProjectStore((state) => state.cancelImport);

  return (
    <Dialog open={pending !== null} onOpenChange={(open) => !open && !importing && cancelImport()}>
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Add this project?</DialogTitle>
          <DialogDescription>
            Review what DevAssist detected. Commands remain editable and are never run until you save them and approve a changeset.
          </DialogDescription>
        </DialogHeader>
        {pending && (
          <div className="space-y-3">
            <div className="border-border bg-muted/30 rounded-md border p-3">
              <p className="text-foreground font-medium">{pending.name}</p>
              <p className="text-muted-foreground mt-1 break-all font-mono text-xs">{pending.rootPath}</p>
            </div>
            <div className="flex items-center gap-2 text-sm">
              <GitBranch className="size-4" strokeWidth={1.5} />
              {pending.inspection.isGit ? "Git repository detected" : "Not a Git repository — file snapshots will be used"}
            </div>
            <div>
              <p className="text-sm font-medium">Detected commands</p>
              {pending.inspection.commands.length === 0 ? (
                <p className="text-muted-foreground mt-1 text-sm">None detected. You can configure them later.</p>
              ) : (
                <ul className="mt-1 space-y-1">
                  {pending.inspection.commands.map((command) => (
                    <li key={command.stage} className="text-muted-foreground flex gap-2 text-sm">
                      <span className="w-12 shrink-0 capitalize">{command.stage}</span>
                      <code className="text-foreground min-w-0 truncate">{command.command}</code>
                    </li>
                  ))}
                </ul>
              )}
            </div>
            {error && <p role="alert" className="text-destructive text-sm">{error}</p>}
          </div>
        )}
        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={importing} onClick={cancelImport}>Cancel</Button>
          <Button size="sm" disabled={importing} onClick={() => void confirmImport()}>
            {importing ? <Loader2 className="size-4 animate-spin" /> : <FolderPlus className="size-4" />}
            {importing ? "Adding…" : "Add project"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

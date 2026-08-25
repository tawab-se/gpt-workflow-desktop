import { useEffect, useState } from "react";
import { FolderOpen } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import * as ipc from "@/lib/ipc";
import type { ProjectCommand, ProjectShell, ProjectStage, SuggestedCommand } from "@/lib/ipc";
import { SHELLS, STAGES } from "@/lib/ipc";
import { useProjectStore } from "@/store/useProjectStore";

const STAGE_LABELS: Record<ProjectStage, string> = {
  build: "Build",
  start: "Start",
  test: "Test",
};

interface AddProjectDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * W6: choose a folder, decide on Git, review suggested commands, add. Every
 * step's state resets when the dialog opens so a cancelled attempt never
 * leaks into the next one.
 */
export function AddProjectDialog({ open, onOpenChange }: AddProjectDialogProps) {
  const create = useProjectStore((s) => s.create);

  const [rootPath, setRootPath] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [isGit, setIsGit] = useState(false);
  const [initGit, setInitGit] = useState(false);
  const [suggestions, setSuggestions] = useState<SuggestedCommand[] | null>(null);
  const [commands, setCommands] = useState<Record<ProjectStage, DraftCommand>>(
    emptyCommands(),
  );
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) return;
    setRootPath(null);
    setName("");
    setIsGit(false);
    setInitGit(false);
    setSuggestions(null);
    setCommands(emptyCommands());
    setError(null);
    setBusy(false);
  }, [open]);

  async function handleChooseFolder() {
    setError(null);
    try {
      const picked = await ipc.pickProjectFolder();
      if (!picked) return;
      setRootPath(picked);
      setName(basename(picked));

      const inspection = await ipc.inspectProjectFolder(picked);
      setSuggestions(inspection.commands);
      setIsGit(inspection.isGit);
      seedFromSuggestions(inspection.commands, setCommands);
    } catch (e) {
      setError(ipc.describeError(e));
    }
  }

  async function handleAdd() {
    if (!rootPath) return;
    setBusy(true);
    setError(null);

    const project = await create({ rootPath, name: name.trim(), initGit });
    if (!project) {
      setBusy(false);
      setError(useProjectStore.getState().error);
      return;
    }

    const toSave: ProjectCommand[] = STAGES.map((stage) => {
      const draft = commands[stage];
      return {
        projectId: project.id,
        stage,
        command: draft.command.trim() || null,
        workingDir: ".",
        shell: draft.shell,
        timeoutSeconds: draft.timeoutSeconds,
        readinessUrl: null,
        readinessTimeoutSeconds: null,
        envJson: "{}",
        enabled: true,
      };
    });

    const saved = await useProjectStore.getState().saveCommands(project.id, toSave);
    setBusy(false);
    if (!saved) {
      setError(useProjectStore.getState().error);
      return;
    }
    onOpenChange(false);
  }

  const step: 1 | 2 | 3 = rootPath === null ? 1 : 2;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-xl">
        <DialogHeader>
          <DialogTitle>Add project</DialogTitle>
          <DialogDescription>
            DevLoop registers a local folder, detects Git, and suggests
            build/start/test commands you can edit before saving.
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-5">
          <div className="space-y-2">
            <Label>1. Choose folder</Label>
            <div className="flex items-center gap-2">
              <Button variant="secondary" onClick={handleChooseFolder} disabled={busy}>
                <FolderOpen className="size-4" strokeWidth={1.5} />
                Choose folder…
              </Button>
              {rootPath && (
                <span className="text-muted-foreground truncate font-mono text-xs">
                  {rootPath}
                </span>
              )}
            </div>
            {rootPath && (
              <div className="space-y-1.5 pt-1">
                <Label htmlFor="project-name">Name</Label>
                <Input
                  id="project-name"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                />
              </div>
            )}
          </div>

          {step >= 2 && (
            <div className="space-y-2">
              <Label>2. Git</Label>
              {isGit ? (
                <p className="text-ui">Git repository detected.</p>
              ) : (
                <div className="space-y-2">
                  <p className="text-muted-foreground text-ui">
                    This folder is not a Git repository. DevLoop uses Git
                    checkpoints to make every change reversible.
                  </p>
                  <label className="flex items-center gap-2 text-ui">
                    <input
                      type="checkbox"
                      checked={initGit}
                      onChange={(e) => setInitGit(e.target.checked)}
                    />
                    Initialise a Git repository here
                  </label>
                  <p className="text-muted-foreground text-xs">
                    Without Git, checkpoints fall back to file snapshots.
                  </p>
                </div>
              )}
            </div>
          )}

          {step >= 2 && (
            <div className="space-y-3">
              <Label>3. Commands</Label>
              {STAGES.map((stage) => (
                <CommandRow
                  key={stage}
                  stage={stage}
                  draft={commands[stage]}
                  source={suggestions?.find((s) => s.stage === stage)?.source ?? null}
                  onChange={(next) =>
                    setCommands((prev) => ({ ...prev, [stage]: next }))
                  }
                />
              ))}
              <p className="text-muted-foreground text-xs">
                Nothing runs until you click Apply on a change. Leave a stage
                blank to skip it.
              </p>
            </div>
          )}

          {error && (
            <p role="alert" className="text-destructive text-sm">
              {error}
            </p>
          )}
        </div>

        <DialogFooter>
          <Button variant="ghost" onClick={() => onOpenChange(false)} disabled={busy}>
            Cancel
          </Button>
          <Button onClick={handleAdd} disabled={!rootPath || !name.trim() || busy}>
            Add project
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

interface DraftCommand {
  command: string;
  shell: ProjectShell;
  timeoutSeconds: number;
}

function emptyCommands(): Record<ProjectStage, DraftCommand> {
  return {
    build: { command: "", shell: "powershell", timeoutSeconds: 600 },
    start: { command: "", shell: "powershell", timeoutSeconds: 120 },
    test: { command: "", shell: "powershell", timeoutSeconds: 600 },
  };
}

function seedFromSuggestions(
  suggestions: SuggestedCommand[],
  setCommands: (updater: (prev: Record<ProjectStage, DraftCommand>) => Record<ProjectStage, DraftCommand>) => void,
) {
  setCommands((prev) => {
    const next = { ...prev };
    for (const suggestion of suggestions) {
      next[suggestion.stage] = { ...next[suggestion.stage], command: suggestion.command };
    }
    return next;
  });
}

function CommandRow({
  stage,
  draft,
  source,
  onChange,
}: {
  stage: ProjectStage;
  draft: DraftCommand;
  source: string | null;
  onChange: (next: DraftCommand) => void;
}) {
  return (
    <div className="space-y-1">
      <div className="flex items-center justify-between">
        <Label htmlFor={`command-${stage}`}>{STAGE_LABELS[stage]}</Label>
        {source && (
          <span className="text-muted-foreground text-xs">from {source}</span>
        )}
      </div>
      <div className="flex gap-2">
        <Input
          id={`command-${stage}`}
          value={draft.command}
          onChange={(e) => onChange({ ...draft, command: e.target.value })}
          placeholder="e.g. npm run build"
          className="flex-1"
        />
        <Select
          value={draft.shell}
          onValueChange={(shell) => onChange({ ...draft, shell: shell as ProjectShell })}
        >
          <SelectTrigger>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {SHELLS.map((shell) => (
              <SelectItem key={shell} value={shell}>
                {shell}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
    </div>
  );
}

function basename(path: string): string {
  const normalised = path.replace(/[/\\]+$/, "");
  const segments = normalised.split(/[/\\]/);
  return segments[segments.length - 1] || path;
}

import { useEffect, useState } from "react";
import { Archive, FolderOpen } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import * as ipc from "@/lib/ipc";
import type { Project, ProjectCommand, ProjectShell, ProjectStage } from "@/lib/ipc";
import { SHELLS, STAGES } from "@/lib/ipc";
import { useProjectStore } from "@/store/useProjectStore";

const STAGE_LABELS: Record<ProjectStage, string> = {
  build: "Build",
  start: "Start",
  test: "Test",
};

interface ProjectSettingsSheetProps {
  project: Project | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * W7: General / Commands / Context / Danger, in a right-side sheet. Save is
 * explicit — nothing here writes until the corresponding button is clicked.
 */
export function ProjectSettingsSheet({
  project,
  open,
  onOpenChange,
}: ProjectSettingsSheetProps) {
  const update = useProjectStore((s) => s.update);
  const archive = useProjectStore((s) => s.archive);
  const saveCommands = useProjectStore((s) => s.saveCommands);

  const [name, setName] = useState("");
  const [appUrl, setAppUrl] = useState("");
  const [instructions, setInstructions] = useState("");
  const [discoveryEnabled, setDiscoveryEnabled] = useState(true);
  const [commands, setCommands] = useState<ProjectCommand[]>([]);
  const [dirty, setDirty] = useState(false);
  const [confirmArchive, setConfirmArchive] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Re-seed whenever the sheet opens for a project, so an unsaved edit from a
  // previous visit never lingers into the next one.
  useEffect(() => {
    if (!open || !project) return;
    setName(project.name);
    setAppUrl(project.appUrl ?? "");
    setInstructions(project.instructions);
    setDiscoveryEnabled(project.discoveryEnabled);
    setDirty(false);
    setConfirmArchive(false);
    setError(null);
    setStatus(null);
    void ipc
      .getProjectCommands(project.id)
      .then(setCommands)
      .catch((e) => setError(ipc.describeError(e)));
  }, [open, project]);

  function markDirty<T>(setter: (value: T) => void) {
    return (value: T) => {
      setter(value);
      setDirty(true);
      setStatus(null);
    };
  }

  function updateCommand(stage: ProjectStage, patch: Partial<ProjectCommand>) {
    setCommands((prev) =>
      prev.map((c) => (c.stage === stage ? { ...c, ...patch } : c)),
    );
    setDirty(true);
    setStatus(null);
  }

  async function handleSave() {
    if (!project) return;
    setBusy(true);
    setError(null);

    const generalOk = await update({
      id: project.id,
      name: name.trim(),
      appUrl: appUrl.trim() || null,
      instructions,
      discoveryEnabled,
    });
    if (!generalOk) {
      setBusy(false);
      setError(useProjectStore.getState().error);
      return;
    }

    const commandsOk = await saveCommands(project.id, commands);
    setBusy(false);
    if (!commandsOk) {
      setError(useProjectStore.getState().error);
      return;
    }

    setDirty(false);
    setStatus("Saved.");
  }

  async function handleArchive() {
    if (!project) return;
    setBusy(true);
    const ok = await archive(project.id);
    setBusy(false);
    if (!ok) {
      setError(useProjectStore.getState().error);
      return;
    }
    onOpenChange(false);
  }

  function handleOpenChange(next: boolean) {
    if (!next && dirty) {
      const discard = window.confirm(
        "Discard unsaved changes to this project?",
      );
      if (!discard) return;
    }
    onOpenChange(next);
  }

  if (!project) return null;

  return (
    <Sheet open={open} onOpenChange={handleOpenChange}>
      <SheetContent className="w-[420px] overflow-y-auto">
        <SheetHeader>
          <SheetTitle>{project.name}</SheetTitle>
          <SheetDescription>Project settings</SheetDescription>
        </SheetHeader>

        <div className="space-y-6">
          <section className="space-y-3">
            <p className="text-muted-foreground text-[11px] tracking-wide uppercase">
              General
            </p>

            <div className="space-y-1.5">
              <Label htmlFor="settings-name">Name</Label>
              <Input
                id="settings-name"
                value={name}
                onChange={(e) => markDirty(setName)(e.target.value)}
              />
            </div>

            <div className="space-y-1.5">
              <Label>Root path</Label>
              <div className="flex items-center gap-2">
                <span className="text-muted-foreground flex-1 truncate font-mono text-xs">
                  {project.rootPath}
                </span>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-7 shrink-0"
                  aria-label="Open folder"
                  onClick={() => void ipc.openProjectFolder(project.id)}
                >
                  <FolderOpen className="size-4" strokeWidth={1.5} />
                </Button>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="settings-app-url">App URL</Label>
              <Input
                id="settings-app-url"
                value={appUrl}
                onChange={(e) => markDirty(setAppUrl)(e.target.value)}
                placeholder="http://localhost:3000"
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="settings-instructions">Instructions</Label>
              <Textarea
                id="settings-instructions"
                rows={4}
                value={instructions}
                onChange={(e) => markDirty(setInstructions)(e.target.value)}
              />
              <p className="text-muted-foreground text-xs">
                Appended to the system prompt for this project.
              </p>
            </div>
          </section>

          <section className="space-y-3">
            <p className="text-muted-foreground text-[11px] tracking-wide uppercase">
              Commands
            </p>
            {STAGES.map((stage) => {
              const command = commands.find((c) => c.stage === stage);
              if (!command) return null;
              return (
                <CommandSection
                  key={stage}
                  stage={stage}
                  command={command}
                  onChange={(patch) => updateCommand(stage, patch)}
                />
              );
            })}
          </section>

          <section className="space-y-2">
            <p className="text-muted-foreground text-[11px] tracking-wide uppercase">
              Context
            </p>
            <div className="flex items-center justify-between">
              <div>
                <p className="text-ui">Automatic file discovery</p>
                <p className="text-muted-foreground text-xs">
                  When off, only pinned files are sent.
                </p>
              </div>
              <Switch
                checked={discoveryEnabled}
                onCheckedChange={markDirty(setDiscoveryEnabled)}
              />
            </div>
          </section>

          {error && (
            <p role="alert" className="text-destructive text-sm">
              {error}
            </p>
          )}
          {status && !error && (
            <p role="status" className="text-muted-foreground text-sm">
              {status}
            </p>
          )}

          <div className="flex gap-2">
            <Button onClick={handleSave} disabled={!dirty || busy}>
              Save
            </Button>
          </div>

          <section className="border-border space-y-2 border-t pt-4">
            <p className="text-destructive text-[11px] tracking-wide uppercase">
              Danger
            </p>
            {confirmArchive ? (
              <div className="space-y-2">
                <p className="text-ui">
                  Archive &ldquo;{project.name}&rdquo;? It will be hidden from
                  the rail. This cannot be undone from the UI.
                </p>
                <div className="flex gap-2">
                  <Button
                    variant="destructive"
                    size="sm"
                    onClick={handleArchive}
                    disabled={busy}
                  >
                    Archive project
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setConfirmArchive(false)}
                  >
                    Cancel
                  </Button>
                </div>
              </div>
            ) : (
              <Button
                variant="outline"
                size="sm"
                onClick={() => setConfirmArchive(true)}
              >
                <Archive className="size-4" strokeWidth={1.5} />
                Archive project
              </Button>
            )}
          </section>
        </div>
      </SheetContent>
    </Sheet>
  );
}

function CommandSection({
  stage,
  command,
  onChange,
}: {
  stage: ProjectStage;
  command: ProjectCommand;
  onChange: (patch: Partial<ProjectCommand>) => void;
}) {
  return (
    <div className="border-border space-y-2 rounded-md border p-2.5">
      <div className="flex items-center justify-between">
        <Label>{STAGE_LABELS[stage]}</Label>
        <div className="flex items-center gap-1.5">
          <span className="text-muted-foreground text-xs">Enabled</span>
          <Switch
            checked={command.enabled}
            onCheckedChange={(enabled) => onChange({ enabled })}
          />
        </div>
      </div>

      <Input
        value={command.command ?? ""}
        onChange={(e) => onChange({ command: e.target.value || null })}
        placeholder="Leave blank to skip this stage"
      />

      <div className="grid grid-cols-2 gap-2">
        <div className="space-y-1">
          <Label className="text-xs">Working directory</Label>
          <Input
            value={command.workingDir}
            onChange={(e) => onChange({ workingDir: e.target.value })}
          />
        </div>
        <div className="space-y-1">
          <Label className="text-xs">Shell</Label>
          <Select
            value={command.shell}
            onValueChange={(shell) => onChange({ shell: shell as ProjectShell })}
          >
            <SelectTrigger className="w-full">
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

      <div className="space-y-1">
        <Label className="text-xs">Timeout (seconds)</Label>
        <Input
          type="number"
          min={1}
          value={command.timeoutSeconds}
          onChange={(e) =>
            onChange({ timeoutSeconds: Number(e.target.value) || 1 })
          }
        />
      </div>

      {stage === "start" && (
        <>
          <div className="space-y-1">
            <Label className="text-xs">Readiness URL</Label>
            <Input
              value={command.readinessUrl ?? ""}
              onChange={(e) => onChange({ readinessUrl: e.target.value || null })}
              placeholder="http://localhost:3000"
            />
          </div>
          <div className="space-y-1">
            <Label className="text-xs">Readiness timeout (seconds)</Label>
            <Input
              type="number"
              min={1}
              value={command.readinessTimeoutSeconds ?? ""}
              onChange={(e) =>
                onChange({
                  readinessTimeoutSeconds: e.target.value
                    ? Number(e.target.value)
                    : null,
                })
              }
            />
          </div>
        </>
      )}

      <EnvVarsEditor
        envJson={command.envJson}
        onChange={(envJson) => onChange({ envJson })}
      />
    </div>
  );
}

/**
 * Key/value rows over `env_json`, per W7. Rows are the editing surface; the
 * flat string object is what actually round-trips to the backend, which
 * validates it as exactly that (a flat object of string values) in
 * `update_project_commands`.
 */
function EnvVarsEditor({
  envJson,
  onChange,
}: {
  envJson: string;
  onChange: (envJson: string) => void;
}) {
  const rows = parseEnvJson(envJson);

  function commit(nextRows: Array<{ key: string; value: string }>) {
    const obj: Record<string, string> = {};
    for (const row of nextRows) {
      if (row.key.trim()) obj[row.key.trim()] = row.value;
    }
    onChange(JSON.stringify(obj));
  }

  return (
    <div className="space-y-1.5">
      <Label className="text-xs">Environment variables</Label>
      {rows.map((row, i) => (
        <div key={i} className="flex gap-1.5">
          <Input
            value={row.key}
            onChange={(e) => {
              const next = [...rows];
              next[i] = { ...row, key: e.target.value };
              commit(next);
            }}
            placeholder="KEY"
            className="flex-1 font-mono text-xs"
          />
          <Input
            value={row.value}
            onChange={(e) => {
              const next = [...rows];
              next[i] = { ...row, value: e.target.value };
              commit(next);
            }}
            placeholder="value"
            className="flex-1 font-mono text-xs"
          />
          <Button
            variant="ghost"
            size="icon"
            className="size-7 shrink-0"
            aria-label="Remove"
            onClick={() => commit(rows.filter((_, j) => j !== i))}
          >
            ×
          </Button>
        </div>
      ))}
      <Button
        variant="outline"
        size="sm"
        onClick={() => commit([...rows, { key: "", value: "" }])}
      >
        Add variable
      </Button>
    </div>
  );
}

function parseEnvJson(raw: string): Array<{ key: string; value: string }> {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return [];
    }
    return Object.entries(parsed as Record<string, unknown>)
      .filter((entry): entry is [string, string] => typeof entry[1] === "string")
      .map(([key, value]) => ({ key, value }));
  } catch {
    return [];
  }
}

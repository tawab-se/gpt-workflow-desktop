import { useEffect, useState } from "react";
import { ChevronRight } from "lucide-react";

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
import { Switch } from "@/components/ui/switch";
import type { ProjectCommand, ProjectShell, ProjectStage } from "@/lib/ipc";
import { SHELLS } from "@/lib/ipc";

export const STAGE_LABELS: Record<ProjectStage, string> = {
  build: "Build",
  start: "Start",
  test: "Test",
};

/**
 * One stage's command row (AGENTS.md section 7): the opaque command string,
 * shell, working directory, timeout, readiness for `start`, and env vars.
 * Nothing here runs anything — the Runner reads the saved rows.
 */
export function CommandSection({
  stage,
  command,
  suggestedFrom,
  onChange,
  errors = [],
}: {
  stage: ProjectStage;
  command: ProjectCommand;
  /** Where a pre-filled suggestion came from (`package.json`), if any. */
  suggestedFrom?: string | null;
  onChange: (patch: Partial<ProjectCommand>) => void;
  errors?: string[];
}) {
  const [advancedOpen, setAdvancedOpen] = useState(false);

  useEffect(() => {
    if (errors.length > 0) setAdvancedOpen(true);
  }, [errors]);

  return (
    <div className="border-border space-y-2.5 rounded-md border p-3">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2">
          <Label>{STAGE_LABELS[stage]}</Label>
          {suggestedFrom && (
            <span className="text-muted-foreground text-xs">suggested from {suggestedFrom}</span>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          <span className="text-muted-foreground text-xs">Enabled</span>
          <Switch checked={command.enabled} onCheckedChange={(enabled) => onChange({ enabled })} />
        </div>
      </div>

      <Input
        value={command.command ?? ""}
        onChange={(e) => onChange({ command: e.target.value || null })}
        placeholder="Leave blank to skip this stage"
        className="font-mono text-[12px]"
        aria-invalid={errors.length > 0}
      />

      <button
        type="button"
        onClick={() => setAdvancedOpen((value) => !value)}
        className="text-muted-foreground hover:text-foreground flex items-center gap-1 text-xs"
        aria-expanded={advancedOpen}
      >
        <ChevronRight
          className={`size-3.5 transition-transform ${advancedOpen ? "rotate-90" : ""}`}
          strokeWidth={1.5}
        />
        Advanced
      </button>

      {advancedOpen && (
        <div className="border-border space-y-2.5 border-t pt-2.5">
          <div className="grid grid-cols-3 gap-2">
            <div className="space-y-1">
              <Label className="text-xs">Working directory</Label>
              <Input
                value={command.workingDir}
                onChange={(e) => onChange({ workingDir: e.target.value })}
                className="font-mono text-[12px]"
                aria-invalid={errors.some((error) => error.includes("working directory"))}
              />
            </div>
            <div className="space-y-1">
              <Label className="text-xs">Shell</Label>
              <Select value={command.shell} onValueChange={(shell) => onChange({ shell: shell as ProjectShell })}>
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
            <div className="space-y-1">
              <Label className="text-xs">Timeout (s)</Label>
              <Input
                type="number"
                min={1}
                value={command.timeoutSeconds}
                onChange={(e) => onChange({ timeoutSeconds: Number(e.target.value) || 1 })}
                aria-invalid={errors.some((error) => error.includes("timeout"))}
              />
            </div>
          </div>

          {stage === "start" && (
            <div className="grid grid-cols-[1fr_9rem] gap-2">
              <div className="space-y-1">
                <Label className="text-xs">Readiness URL</Label>
                <Input
                  value={command.readinessUrl ?? ""}
                  onChange={(e) => onChange({ readinessUrl: e.target.value || null })}
                  placeholder="http://localhost:3000"
                  className="font-mono text-[12px]"
                  aria-invalid={errors.some((error) => error.includes("readiness URL"))}
                />
              </div>
              <div className="space-y-1">
                <Label className="text-xs">Readiness timeout (s)</Label>
                <Input
                  type="number"
                  min={1}
                  value={command.readinessTimeoutSeconds ?? ""}
                  onChange={(e) =>
                    onChange({
                      readinessTimeoutSeconds: e.target.value ? Number(e.target.value) : null,
                    })
                  }
                />
              </div>
            </div>
          )}

          <EnvVarsEditor envJson={command.envJson} onChange={(envJson) => onChange({ envJson })} />
          {errors.length > 0 && (
            <ul role="alert" className="text-destructive list-disc space-y-1 pl-5 text-xs">
              {errors.map((error) => <li key={error}>{error}</li>)}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * Key/value rows over `env_json`. Rows are the editing surface; the flat
 * string object is what round-trips to the backend, which validates it as
 * exactly that in `update_project_commands`.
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
      <Button variant="outline" size="sm" onClick={() => commit([...rows, { key: "", value: "" }])}>
        Add variable
      </Button>
    </div>
  );
}

function parseEnvJson(raw: string): Array<{ key: string; value: string }> {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return [];
    return Object.entries(parsed as Record<string, unknown>)
      .filter((entry): entry is [string, string] => typeof entry[1] === "string")
      .map(([key, value]) => ({ key, value }));
  } catch {
    return [];
  }
}

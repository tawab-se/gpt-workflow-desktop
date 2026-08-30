import { useEffect, useState } from "react";
import { ChevronRight } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import type { ProjectCommand, ProjectStage } from "@/lib/ipc";

export const STAGE_LABELS: Record<ProjectStage, string> = {
  build: "Build",
  start: "Start",
  test: "Test",
};

/**
 * One stage's command row (AGENTS.md section 7): the opaque command string,
 * whether the stage is enabled, and the readiness fields for `start`.
 *
 * The working directory, shell, and timeout are no longer edited here, and
 * environment variables moved to a single project-wide list, since a `.env`
 * belongs to the project rather than to one command. Nothing here runs
 * anything — the Runner reads the saved rows.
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
  const hasAdvanced = stage === "start";

  // Reveal the readiness fields when one of them is what failed. Errors show
  // outside the panel too, so this only matters where the panel exists.
  useEffect(() => {
    if (errors.length > 0 && hasAdvanced) setAdvancedOpen(true);
  }, [errors, hasAdvanced]);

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

      {/* Only `start` still has advanced fields, so build and test would
          otherwise open an empty panel. Errors force it open for any stage. */}
      {hasAdvanced && (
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
      )}

      {advancedOpen && hasAdvanced && (
        <div className="border-border space-y-2.5 border-t pt-2.5">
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

        </div>
      )}

      {errors.length > 0 && (
        <ul role="alert" className="text-destructive list-disc space-y-1 pl-5 text-xs">
          {errors.map((error) => <li key={error}>{error}</li>)}
        </ul>
      )}
    </div>
  );
}

/**
 * Key/value rows over `env_json`. Rows are the editing surface; the flat
 * string object is what round-trips to the backend, which validates it as
 * exactly that in `update_project_commands`.
 *
 * One editor for the project, not one per stage. A `.env` belongs to the
 * project rather than to a single command, and the same variables are what
 * build, start, and test all need. The value is still stored on each command
 * row, because that is the shape the backend and the Runner already read; the
 * caller writes the same string to all three.
 */
export function EnvVarsEditor({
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

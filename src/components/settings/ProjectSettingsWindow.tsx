import { useCallback, useEffect, useMemo, useState } from "react";
import { Archive, Ban, ChevronRight, FolderOpen, GitBranch, Settings2, ShieldOff, Terminal } from "lucide-react";

import { CommandSection, EnvVarsEditor } from "@/components/settings/CommandsSection";
import { SettingsGroup, SettingsShell, type ShellSection } from "@/components/settings/SettingsShell";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import * as ipc from "@/lib/ipc";
import type { ProjectCommand, ProjectStage } from "@/lib/ipc";
import { STAGES } from "@/lib/ipc";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore, type ProjectSettingsSection } from "@/store/useLayoutStore";
import { useProjectStore } from "@/store/useProjectStore";

/**
 * Project Settings (AGENTS.md section 7, section 15 "User control"; UX
 * change U1/U2/U3): General, Automation, and Files & privacy. One dirty-tracked
 * Save covers General, Commands, and the discovery switch; exclusion and
 * deny rules apply immediately (they always did). After a one-click import
 * the window opens with the detected commands pre-filled and unsaved —
 * §7's "user-confirmable".
 */

const SECTIONS: ShellSection<ProjectSettingsSection>[] = [
  { key: "general", label: "General", icon: Settings2, hint: "Name, app URL, and Git" },
  { key: "commands", label: "Automation", icon: Terminal, hint: "Build, start, and test" },
  { key: "context", label: "Files & privacy", icon: ShieldOff, hint: "File discovery and protection" },
];

export function ProjectSettingsWindow() {
  const target = useLayoutStore((s) => s.projectSettings);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const closeProjectSettings = useLayoutStore((s) => s.closeProjectSettings);
  const projects = useProjectStore((s) => s.projects);
  const update = useProjectStore((s) => s.update);
  const archive = useProjectStore((s) => s.archive);
  const saveCommands = useProjectStore((s) => s.saveCommands);
  const initGit = useProjectStore((s) => s.initGit);
  const bumpRules = useContextStore((s) => s.bumpRules);

  const project = useMemo(
    () => (target ? (projects.find((p) => p.id === target.id) ?? null) : null),
    [target, projects],
  );
  const open = target !== null && project !== null;
  const requestedSection: ProjectSettingsSection = target?.section ?? "general";
  const active: ProjectSettingsSection = requestedSection === "danger" ? "general" : requestedSection;

  const [name, setName] = useState("");
  const [appUrl, setAppUrl] = useState("");
  /** Whether *this* field was typed into, as distinct from the window
   *  being dirty for some other reason. A run that detects an address
   *  while the window sits open should still be followed. */
  const [appUrlEdited, setAppUrlEdited] = useState(false);
  const [instructions, setInstructions] = useState("");
  const [discoveryEnabled, setDiscoveryEnabled] = useState(true);
  const [commands, setCommands] = useState<ProjectCommand[]>([]);
  const [suggestedFrom, setSuggestedFrom] = useState<Partial<Record<ProjectStage, string>>>({});
  const [rules, setRules] = useState<ipc.ContextRule[] | null>(null);
  const [denyPattern, setDenyPattern] = useState("");
  const [dirty, setDirty] = useState(false);
  const [confirmArchive, setConfirmArchive] = useState(false);
  const [instructionsOpen, setInstructionsOpen] = useState(false);
  const [builtInsOpen, setBuiltInsOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const loadRules = useCallback(async (projectId: number) => {
    try {
      setRules(await ipc.listContextRules(projectId));
    } catch (e) {
      setError(ipc.describeError(e));
    }
  }, []);

  // Re-seed whenever the window opens for a project (or a different one).
  useEffect(() => {
    if (!target || !project) return;
    setName(project.name);
    setAppUrl(project.appUrl ?? "");
    setAppUrlEdited(false);
    setInstructions(project.instructions);
    setDiscoveryEnabled(project.discoveryEnabled);
    setDirty(false);
    setConfirmArchive(false);
    setInstructionsOpen(false);
    setBuiltInsOpen(false);
    setError(null);
    setStatus(null);
    setDenyPattern("");
    setRules(null);
    void loadRules(project.id);
    void ipc
      .getProjectCommands(project.id)
      .then((loaded) => {
        const prefill = target.prefill ?? [];
        if (prefill.length === 0) {
          setCommands(loaded);
          setSuggestedFrom({});
          return;
        }
        // U2: detected commands pre-fill empty stages and leave the window
        // dirty — nothing is written until Save.
        const from: Partial<Record<ProjectStage, string>> = {};
        const next = loaded.map((c) => {
          const suggestion = prefill.find((s) => s.stage === c.stage);
          if (!suggestion || (c.command && c.command.trim())) return c;
          from[c.stage] = suggestion.source;
          return { ...c, command: suggestion.command };
        });
        setCommands(next);
        setSuggestedFrom(from);
        setDirty(Object.keys(from).length > 0);
        if (Object.keys(from).length > 0) {
          setStatus("Detected commands are filled in — review and Save to keep them.");
        }
      })
      .catch((e) => setError(ipc.describeError(e)));
    // `target` identity changes on every open; that is the intended trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target?.id, target?.prefill, project?.id]);

  // A run can detect the address while this window is open. Follow it until
  // the field is typed into; after that the typed value stands.
  useEffect(() => {
    if (!appUrlEdited) setAppUrl(project?.appUrl ?? "");
  }, [project?.appUrl, appUrlEdited]);

  function markDirty<T>(setter: (value: T) => void) {
    return (value: T) => {
      setter(value);
      setDirty(true);
      setStatus(null);
    };
  }

  function updateCommand(stage: ProjectStage, patch: Partial<ProjectCommand>) {
    setCommands((prev) => prev.map((c) => (c.stage === stage ? { ...c, ...patch } : c)));
    setDirty(true);
    setStatus(null);
  }

  /**
   * Environment variables belong to the project, so one list is written to
   * every stage's row. The column stays per-command because that is what the
   * backend validates and the Runner reads; only the editing surface is
   * shared.
   */
  function setProjectEnv(envJson: string) {
    setCommands((prev) => prev.map((c) => ({ ...c, envJson })));
    setDirty(true);
    setStatus(null);
  }

  const nameProblem = name.trim() ? null : "Project name is required.";
  const appUrlProblem = appUrl.trim() && !/^https?:\/\//i.test(appUrl.trim())
    ? "App URL must start with http:// or https://."
    : null;
  const commandProblems = Object.fromEntries(
    commands.map((command) => [command.stage, validateCommand(command)]),
  ) as Record<ProjectStage, string[]>;
  const firstCommandProblem = STAGES.flatMap((stage) => commandProblems[stage] ?? [])[0] ?? null;

  async function handleSave() {
    if (!project) return;
    if (nameProblem || appUrlProblem) {
      setError(nameProblem ?? appUrlProblem);
      openProjectSettings(project.id, "general", target?.prefill ?? null);
      return;
    }
    if (firstCommandProblem) {
      setError(firstCommandProblem);
      openProjectSettings(project.id, "commands", target?.prefill ?? null);
      return;
    }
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
    setAppUrlEdited(false);
    setSuggestedFrom({});
    setStatus("Saved.");
    bumpRules();
  }

  async function handleInitGit() {
    if (!project) return;
    setBusy(true);
    const ok = await initGit(project.id);
    setBusy(false);
    setStatus(ok ? "Git repository initialised." : null);
    if (!ok) setError(useProjectStore.getState().error);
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
    closeProjectSettings();
  }

  async function addRule(kind: ipc.RuleKind, pattern: string) {
    if (!project) return;
    try {
      await ipc.addContextRule(project.id, kind, pattern);
      await loadRules(project.id);
      bumpRules();
    } catch (e) {
      setError(ipc.describeError(e));
    }
  }

  async function removeRule(rule: ipc.ContextRule) {
    if (!project) return;
    try {
      await ipc.removeContextRule(rule.id);
      await loadRules(project.id);
      bumpRules();
    } catch (e) {
      setError(ipc.describeError(e));
    }
  }

  function handleOpenChange(next: boolean) {
    if (next) return;
    if (dirty && !window.confirm("Discard unsaved changes to this project?")) return;
    closeProjectSettings();
  }

  if (!project) return null;

  const excludes = (rules ?? []).filter((r) => r.kind === "exclude");
  const denies = (rules ?? []).filter((r) => r.kind === "deny");
  const builtInDenies = denies.filter((r) => r.builtin);
  const customDenies = denies.filter((r) => !r.builtin);

  const note = error ? (
    <span role="alert" className="text-destructive">
      {error}
    </span>
  ) : status ? (
    <span role="status">{status}</span>
  ) : dirty ? (
    <span>Unsaved changes.</span>
  ) : null;

  const footer = (
    <>
      <Button variant="ghost" size="sm" onClick={() => handleOpenChange(false)} disabled={busy}>
        {dirty ? "Discard" : "Close"}
      </Button>
      <Button size="sm" onClick={handleSave} disabled={!dirty || busy}>
        Save
      </Button>
    </>
  );

  return (
    <SettingsShell
      open={open}
      onOpenChange={handleOpenChange}
      title={project.name}
      subtitle={project.rootPath}
      sections={SECTIONS}
      active={active}
      onSelect={(key) => openProjectSettings(project.id, key, target?.prefill ?? null)}
      footer={footer}
      footerNote={note}
    >
      {active === "general" && (
        <>
          <SettingsGroup title="Project">
            <div className="space-y-1.5">
              <Label htmlFor="settings-name">Name</Label>
              <Input id="settings-name" aria-invalid={Boolean(nameProblem)} value={name} onChange={(e) => markDirty(setName)(e.target.value)} />
              {nameProblem && <p role="alert" className="text-destructive text-xs">{nameProblem}</p>}
            </div>
            <div className="space-y-1.5">
              <Label>Folder</Label>
              <div className="flex items-center gap-2">
                <span className="text-muted-foreground flex-1 truncate font-mono text-xs">{project.rootPath}</span>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-7 shrink-0"
                  aria-label="Open folder"
                  title="Reveal in the file manager"
                  onClick={() => void ipc.openProjectFolder(project.id)}
                >
                  <FolderOpen className="size-4" strokeWidth={1.5} />
                </Button>
              </div>
            </div>
            {/* Detected from the start command's output, because a dev server
                picks its own port and moves when the preferred one is busy.
                Still typed-in-able: detection needs the server to announce an
                address, and one that never does would otherwise leave the
                preview with no way to be pointed anywhere. */}
            <div className="space-y-1.5">
              <Label htmlFor="settings-app-url">App URL</Label>
              <Input
                id="settings-app-url"
                aria-invalid={Boolean(appUrlProblem)}
                value={appUrl}
                onChange={(e) => {
                  setAppUrlEdited(true);
                  markDirty(setAppUrl)(e.target.value);
                }}
                placeholder="http://localhost:3000"
              />
              <p className="text-muted-foreground text-xs">
                Filled in from the address your start command reports, so the preview
                follows the port the server actually used. Set it yourself if your
                server does not announce one.
              </p>
              {appUrlProblem && <p role="alert" className="text-destructive text-xs">{appUrlProblem}</p>}
            </div>
          </SettingsGroup>

          <button
            type="button"
            onClick={() => setInstructionsOpen((value) => !value)}
            className="hover:bg-muted/40 flex w-full items-center gap-2 rounded-md px-2 py-2 text-left transition-colors"
            aria-expanded={instructionsOpen}
          >
            <ChevronRight
              className={`text-muted-foreground size-3.5 shrink-0 transition-transform ${instructionsOpen ? "rotate-90" : ""}`}
              strokeWidth={1.5}
            />
            <span className="min-w-0">
              <span className="block text-ui font-medium">Additional instructions</span>
              <span className="text-muted-foreground block text-xs">
                Optional coding conventions and project-specific guidance.
              </span>
            </span>
          </button>
          {instructionsOpen && (
            <SettingsGroup title="Additional instructions">
              <Textarea
                id="settings-instructions"
                rows={5}
                value={instructions}
                onChange={(e) => markDirty(setInstructions)(e.target.value)}
                placeholder="Coding conventions, what to avoid, how to run things…"
              />
            </SettingsGroup>
          )}

          <SettingsGroup
            title="Git"
            description="DevAssist commits a checkpoint before every apply, so a run is always reversible."
          >
            {project.isGit ? (
              <p className="flex items-center gap-2 text-ui">
                <GitBranch className="size-4" strokeWidth={1.5} />
                Git repository detected.
              </p>
            ) : (
              <div className="space-y-2">
                <p className="text-ui">
                  <Badge variant="warning">not a repository</Badge>
                  <span className="text-muted-foreground ml-2">
                    Without Git, checkpoints fall back to file snapshots of the touched files.
                  </span>
                </p>
                <Button size="sm" variant="secondary" onClick={handleInitGit} disabled={busy}>
                  <GitBranch className="size-4" strokeWidth={1.5} />
                  Initialise Git here
                </Button>
              </div>
            )}
          </SettingsGroup>

          <SettingsGroup
            title="Archive project"
            description="Hides this project from the app. It can be restored from the project switcher; project files are never deleted."
          >
            {confirmArchive ? (
              <div className="space-y-2">
                <p className="text-ui">
                  Archive &ldquo;{project.name}&rdquo;? Its saved history stays in DevAssist.
                </p>
                <div className="flex gap-2">
                  <Button variant="destructive" size="sm" onClick={handleArchive} disabled={busy}>
                    Archive project
                  </Button>
                  <Button variant="ghost" size="sm" onClick={() => setConfirmArchive(false)}>
                    Cancel
                  </Button>
                </div>
              </div>
            ) : (
              <Button variant="outline" size="sm" onClick={() => setConfirmArchive(true)}>
                <Archive className="size-4" strokeWidth={1.5} />
                Archive project
              </Button>
            )}
          </SettingsGroup>
        </>
      )}

      {active === "commands" && (
        <SettingsGroup
          title="Automation"
          description="Set the commands DevAssist uses after you approve a change. Leave a command blank to skip that step."
        >
          {STAGES.map((stage) => {
            const command = commands.find((c) => c.stage === stage);
            if (!command) return null;
            return (
              <CommandSection
                key={stage}
                stage={stage}
                command={command}
                suggestedFrom={suggestedFrom[stage] ?? null}
                errors={commandProblems[stage] ?? []}
                onChange={(patch) => updateCommand(stage, patch)}
              />
            );
          })}

          {/* One list for the project. A `.env` is not per-command, so the
              same variables are written to every stage's row. */}
          <div className="border-border border-t pt-3">
            <EnvVarsEditor
              // Every row carries the same value, so any one of them is the
              // project's list. Named rather than indexed, so the display does
              // not depend on the order the rows arrive in.
              envJson={commands.find((c) => c.stage === "build")?.envJson ?? "{}"}
              onChange={setProjectEnv}
            />
            <p className="text-muted-foreground mt-1.5 text-xs">
              Passed to the build, start, and test commands.
            </p>
          </div>
        </SettingsGroup>
      )}

      {active === "context" && (
        <>
          <SettingsGroup title="Automatic file discovery">
            <div className="flex items-start justify-between gap-4">
              <p className="text-muted-foreground text-xs">
                When on, DevAssist searches the project for the files a request needs and shows what
                it selected before sending. When off, only the files you explicitly add to a
                message&apos;s context are sent.
              </p>
              <Switch checked={discoveryEnabled} onCheckedChange={markDirty(setDiscoveryEnabled)} />
            </div>
          </SettingsGroup>

          <SettingsGroup
            title="Exclusions"
            description="Never sent, even when discovery or an error trace names them. Changes here apply immediately project-wide."
          >
            {rules === null ? (
              <p className="text-muted-foreground text-ui">Loading…</p>
            ) : excludes.length === 0 ? (
              <p className="text-muted-foreground text-ui">No exclusions.</p>
            ) : (
              <ul className="divide-border divide-y">
                {excludes.map((rule) => (
                  <li key={rule.id} className="flex items-center gap-2 py-1.5 text-ui">
                    <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{rule.pattern}</span>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-6 shrink-0"
                      aria-label={`Remove ${rule.pattern}`}
                      onClick={() => void removeRule(rule)}
                    >
                      <Ban className="size-3.5" strokeWidth={1.5} />
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </SettingsGroup>

          <SettingsGroup
            title="Secret protection"
            description="Sensitive files matching these patterns are never sent to the model."
          >
            <button
              type="button"
              onClick={() => setBuiltInsOpen((value) => !value)}
              className="hover:bg-muted/40 flex w-full items-center gap-2 rounded-md px-2 py-2 text-left transition-colors"
              aria-expanded={builtInsOpen}
            >
              <ChevronRight
                className={`text-muted-foreground size-3.5 shrink-0 transition-transform ${builtInsOpen ? "rotate-90" : ""}`}
                strokeWidth={1.5}
              />
              <span className="text-ui">
                {rules === null ? "Loading built-in protections…" : `${builtInDenies.length} built-in protections active`}
              </span>
            </button>
            {builtInsOpen && builtInDenies.length > 0 && (
              <ul className="divide-border divide-y pl-5">
                {builtInDenies.map((rule) => (
                  <li key={rule.id} className="flex items-center gap-2 py-1.5 text-ui">
                    <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{rule.pattern}</span>
                    <span className="text-muted-foreground shrink-0 text-[11px]">built in</span>
                  </li>
                ))}
              </ul>
            )}
            <div className="space-y-1.5">
              <Label>Custom protected patterns</Label>
              {customDenies.length === 0 ? (
                <p className="text-muted-foreground text-xs">No custom patterns.</p>
              ) : (
                <ul className="divide-border divide-y">
                  {customDenies.map((rule) => (
                    <li key={rule.id} className="flex items-center gap-2 py-1.5 text-ui">
                      <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{rule.pattern}</span>
                      <Button
                        variant="ghost"
                        size="icon"
                        className="size-6 shrink-0"
                        aria-label={`Remove ${rule.pattern}`}
                        onClick={() => void removeRule(rule)}
                      >
                        <Ban className="size-3.5" strokeWidth={1.5} />
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <form
              className="flex items-center gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                const trimmed = denyPattern.trim();
                if (!trimmed) return;
                void addRule("deny", trimmed);
                setDenyPattern("");
              }}
            >
              <Input
                value={denyPattern}
                onChange={(e) => setDenyPattern(e.target.value)}
                placeholder="e.g. config/*.secret.json"
                aria-label="Deny pattern"
                className="h-8 font-mono text-[12px]"
              />
              <Button type="submit" size="sm" variant="outline" disabled={!denyPattern.trim()}>
                Add pattern
              </Button>
            </form>
          </SettingsGroup>
        </>
      )}
    </SettingsShell>
  );
}

// The working directory, shell, and timeout are no longer shown, so they are
// not validated here: a complaint about a field with no input would be a dead
// end for the user. The backend still checks all three, which is where a bad
// stored value has to be caught anyway.
function validateCommand(command: ProjectCommand): string[] {
  const errors: string[] = [];
  if (command.readinessUrl && !/^https?:\/\//i.test(command.readinessUrl.trim())) {
    errors.push(`${command.stage}: readiness URL must start with http:// or https://.`);
  }
  try {
    const env: unknown = JSON.parse(command.envJson);
    if (!env || typeof env !== "object" || Array.isArray(env) || Object.values(env).some((value) => typeof value !== "string")) {
      errors.push(`${command.stage}: environment variables must be text key/value pairs.`);
    }
  } catch {
    errors.push(`${command.stage}: environment variables are not valid JSON.`);
  }
  return errors;
}

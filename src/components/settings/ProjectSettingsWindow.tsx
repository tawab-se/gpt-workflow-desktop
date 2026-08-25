import { useCallback, useEffect, useMemo, useState } from "react";
import { Archive, Ban, FolderOpen, GitBranch, Settings2, ShieldOff, Terminal, TriangleAlert } from "lucide-react";

import { CommandSection } from "@/components/settings/CommandsSection";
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
 * change U1/U2/U3): General, Commands, Context, Danger. One dirty-tracked
 * Save covers General, Commands, and the discovery switch; exclusion and
 * deny rules apply immediately (they always did). After a one-click import
 * the window opens with the detected commands pre-filled and unsaved —
 * §7's "user-confirmable".
 */

const SECTIONS: ShellSection<ProjectSettingsSection>[] = [
  { key: "general", label: "General", icon: Settings2, hint: "Name, URL, instructions, Git" },
  { key: "commands", label: "Commands", icon: Terminal, hint: "Build, start, test" },
  { key: "context", label: "Context", icon: ShieldOff, hint: "Discovery, exclusions, secrets" },
  { key: "danger", label: "Danger", icon: TriangleAlert, danger: true },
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
  const active: ProjectSettingsSection = target?.section ?? "general";

  const [name, setName] = useState("");
  const [appUrl, setAppUrl] = useState("");
  const [instructions, setInstructions] = useState("");
  const [discoveryEnabled, setDiscoveryEnabled] = useState(true);
  const [commands, setCommands] = useState<ProjectCommand[]>([]);
  const [suggestedFrom, setSuggestedFrom] = useState<Partial<Record<ProjectStage, string>>>({});
  const [rules, setRules] = useState<ipc.ContextRule[] | null>(null);
  const [denyPattern, setDenyPattern] = useState("");
  const [dirty, setDirty] = useState(false);
  const [confirmArchive, setConfirmArchive] = useState(false);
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
    setInstructions(project.instructions);
    setDiscoveryEnabled(project.discoveryEnabled);
    setDirty(false);
    setConfirmArchive(false);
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

  const note = error ? (
    <span role="alert" className="text-destructive">
      {error}
    </span>
  ) : status ? (
    <span role="status">{status}</span>
  ) : dirty ? (
    <span>Unsaved changes.</span>
  ) : null;

  const footer =
    active === "danger" ? undefined : (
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
              <Input id="settings-name" value={name} onChange={(e) => markDirty(setName)(e.target.value)} />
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
            <div className="space-y-1.5">
              <Label htmlFor="settings-app-url">App URL</Label>
              <Input
                id="settings-app-url"
                value={appUrl}
                onChange={(e) => markDirty(setAppUrl)(e.target.value)}
                placeholder="http://localhost:3000"
              />
              <p className="text-muted-foreground text-xs">
                Opened by the Open App button after a successful run. Never guessed.
              </p>
            </div>
          </SettingsGroup>

          <SettingsGroup
            title="Instructions"
            description="Appended to the system prompt for every message in this project."
          >
            <Textarea
              id="settings-instructions"
              rows={5}
              value={instructions}
              onChange={(e) => markDirty(setInstructions)(e.target.value)}
              placeholder="Coding conventions, what to avoid, how to run things…"
            />
          </SettingsGroup>

          <SettingsGroup
            title="Git"
            description="DevLoop commits a checkpoint before every apply, so a run is always reversible."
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
        </>
      )}

      {active === "commands" && (
        <SettingsGroup
          title="Stages"
          description="Each stage is your own command, run as-is. Leave one blank to skip it. Nothing runs until you click Apply on a change."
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
                onChange={(patch) => updateCommand(stage, patch)}
              />
            );
          })}
        </SettingsGroup>
      )}

      {active === "context" && (
        <>
          <SettingsGroup title="Automatic file discovery">
            <div className="flex items-start justify-between gap-4">
              <p className="text-muted-foreground text-xs">
                When on, DevLoop searches the project for the files a request needs and shows the
                set in the Files tab before sending. When off, only the files you attach to a
                message are sent.
              </p>
              <Switch checked={discoveryEnabled} onCheckedChange={markDirty(setDiscoveryEnabled)} />
            </div>
          </SettingsGroup>

          <SettingsGroup
            title="Exclusions"
            description="Never sent, even when discovery or an error trace names them. Add one from the Files tab's row controls; remove here."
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
            title="Secret denylist"
            description="Files matching these patterns are withheld from every prompt and reported when withheld. Built-in patterns cannot be removed; add your own below."
          >
            {denies.length > 0 && (
              <ul className="divide-border divide-y">
                {denies.map((rule) => (
                  <li key={rule.id} className="flex items-center gap-2 py-1.5 text-ui">
                    <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{rule.pattern}</span>
                    {rule.builtin ? (
                      <span className="text-muted-foreground shrink-0 text-[11px]">built in</span>
                    ) : (
                      <Button
                        variant="ghost"
                        size="icon"
                        className="size-6 shrink-0"
                        aria-label={`Remove ${rule.pattern}`}
                        onClick={() => void removeRule(rule)}
                      >
                        <Ban className="size-3.5" strokeWidth={1.5} />
                      </Button>
                    )}
                  </li>
                ))}
              </ul>
            )}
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

      {active === "danger" && (
        <SettingsGroup
          title="Archive project"
          description="Hides the project from the rail. Its conversations, runs, and checkpoints stay in the database; nothing in the folder is touched."
        >
          {confirmArchive ? (
            <div className="space-y-2">
              <p className="text-ui">Archive &ldquo;{project.name}&rdquo;? This cannot be undone from the UI.</p>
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
      )}
    </SettingsShell>
  );
}

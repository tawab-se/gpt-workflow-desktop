import { useCallback, useEffect, useState } from "react";
import { Play, Square } from "lucide-react";

import { Button } from "@/components/ui/button";
import * as ipc from "@/lib/ipc";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * Runs the project's own saved start command.
 *
 * The command is read from the project, never guessed, so this works for any
 * stack: `npm run dev`, `ng serve`, `php artisan serve`, or whatever the user
 * typed. It is shown before it runs, because a command that starts a process
 * on the machine should not be a surprise.
 *
 * No model is involved, so starting a project costs nothing.
 */
export function StartProjectButton({
  projectId,
  configuredUrl,
  onStarted,
}: {
  projectId: number;
  /** The project's saved app URL, to compare against what the server reports. */
  configuredUrl?: string;
  /** Called with the address the server reported, when it reported one. */
  onStarted?: (url: string | null) => void;
}) {
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const [plan, setPlan] = useState<ipc.StartPlan | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setPlan(await ipc.projectStartPlan(projectId));
    } catch {
      // A project that cannot be read has nothing to offer here; the pane's
      // own states already say why.
      setPlan(null);
    }
  }, [projectId]);

  useEffect(() => {
    setConfirming(false);
    setError(null);
    void load();
  }, [load]);

  async function start() {
    setBusy(true);
    setError(null);
    try {
      const outcome = await ipc.startProject(projectId);
      setConfirming(false);
      onStarted?.(outcome.url);
      if (outcome.url === null) {
        setError(
          "The command is running but did not report an address. Set the app URL in project settings if it serves on one.",
        );
      } else if (configuredUrl && outcome.url !== configuredUrl) {
        // The address the server reported is not the one the preview is
        // pointed at, so the pane will stay empty. Changing the app URL does
        // not change where the command serves — that lives in the command
        // itself — and this is the only moment both values are known.
        setError(
          `The app is serving on ${outcome.url}, but this project's app URL is ${configuredUrl}, so the preview looks at the wrong address. Either set the app URL to ${outcome.url}, or change the port in the start command.`,
        );
      }
    } catch (e) {
      setError(ipc.describeError(e));
    } finally {
      setBusy(false);
      void load();
    }
  }

  async function stop() {
    setBusy(true);
    try {
      await ipc.stopProject(projectId);
    } finally {
      setBusy(false);
      void load();
    }
  }

  if (plan === null) return null;

  // Nothing is guessed for a project with no command: the honest answer names
  // where to set one.
  if (plan.command === null) {
    return (
      <div className="flex flex-col items-center gap-1.5">
        <Button
          size="sm"
          variant="outline"
          onClick={() => openProjectSettings(projectId, "commands")}
        >
          Set a start command
        </Button>
        <p className="text-muted-foreground max-w-xs text-center text-xs">
          This project has no start command saved, so there is nothing to run yet.
        </p>
      </div>
    );
  }

  if (plan.running) {
    return (
      <div className="flex flex-col items-center gap-1.5">
        <Button size="sm" variant="outline" disabled={busy} onClick={() => void stop()}>
          <Square className="size-3.5" strokeWidth={1.5} />
          {busy ? "Stopping…" : "Stop the app"}
        </Button>
        <p className="text-muted-foreground font-mono text-xs">{plan.command}</p>
        {error && (
          <p role="alert" className="text-destructive max-w-sm text-center text-xs">
            {error}
          </p>
        )}
      </div>
    );
  }

  if (confirming) {
    return (
      <div className="flex flex-col items-center gap-2">
        <p className="text-muted-foreground text-center text-xs">
          Run this command to start the app?
        </p>
        <code className="bg-muted text-foreground rounded px-2 py-1 font-mono text-xs">
          {plan.command}
        </code>
        <div className="flex items-center gap-2">
          <Button size="sm" disabled={busy} onClick={() => void start()}>
            {busy ? "Starting…" : "Start"}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => setConfirming(false)}
          >
            Cancel
          </Button>
        </div>
        {error && (
          <p role="alert" className="text-destructive max-w-xs text-center text-xs">
            {error}
          </p>
        )}
      </div>
    );
  }

  return (
    <div className="flex flex-col items-center gap-1.5">
      <Button size="sm" variant="outline" onClick={() => setConfirming(true)}>
        <Play className="size-3.5" strokeWidth={1.5} />
        Start the app
      </Button>
      {error && (
        <p role="alert" className="text-destructive max-w-xs text-center text-xs">
          {error}
        </p>
      )}
    </div>
  );
}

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
  onRecheck,
}: {
  projectId: number;
  /** The project's saved app URL, to compare against what the server reports. */
  configuredUrl?: string;
  /** Called with the address the server reported, when it reported one. */
  onStarted?: (url: string | null) => void;
  /**
   * Ask again whether the project can be served as static files.
   *
   * A project with no start command is not necessarily unrunnable: a
   * hand-written HTML project is served directly, and whether it *can* be
   * depends on a file existing. Offering to re-check is more useful than
   * sending the user to set a command they do not need.
   */
  onRecheck?: () => void;
}) {
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const [plan, setPlan] = useState<ipc.StartPlan | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** A failed command's own output, shown under the reason. */
  const [output, setOutput] = useState<string | null>(null);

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
    setOutput(null);
    void load();
  }, [load]);

  // The plan is read once on mount, so a project whose commands the backend
  // only just detected — the agent having scaffolded it into an empty folder —
  // would keep showing "no start command" until something else remounted
  // this. Re-read when that detection lands.
  useEffect(() => {
    const unlisten = ipc.onProjectCommandsDetected(({ projectId: id }) => {
      if (id === projectId) void load();
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [projectId, load]);

  async function start() {
    setBusy(true);
    setError(null);
    setOutput(null);
    try {
      const outcome = await ipc.startProject(projectId);
      setConfirming(false);
      onStarted?.(outcome.url);
      if (outcome.failure) {
        // The command exited rather than serving, and the backend classified
        // why. Saying "did not report an address" here would describe a
        // server that is still coming up, which is the opposite of what
        // happened.
        setError(
          `The app did not start: ${outcome.failure}.`,
        );
        setOutput(outcome.output);
      } else if (outcome.url === null) {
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

  /**
   * The error, with a failed command's own output under it.
   *
   * A classified reason covers the common causes; anything else is only
   * knowable from what the command printed, so it is shown rather than
   * left in a log file the user would have to go and find.
   */
  const problem = error && (
    <div className="flex max-w-sm flex-col items-center gap-1.5">
      <p role="alert" className="text-destructive text-center text-xs">
        {error}
      </p>
      {output && (
        <pre className="bg-muted text-muted-foreground scrollbar-visible max-h-32 w-full overflow-auto rounded px-2 py-1.5 text-left font-mono text-[10.5px] leading-relaxed whitespace-pre-wrap">
          {output}
        </pre>
      )}
    </div>
  );

  if (plan === null) return null;

  // A project with no start command is usually not misconfigured — it is a
  // folder of HTML files, which this app serves itself. The old wording led
  // with "set a start command", which sent the user to configure something
  // their project has no use for; the page they asked for simply had not been
  // written yet, or was found a moment later.
  if (plan.command === null) {
    return (
      <div className="flex flex-col items-center gap-2">
        {onRecheck && (
          <Button size="sm" variant="outline" onClick={onRecheck}>
            Look again
          </Button>
        )}
        <p className="text-muted-foreground max-w-xs text-center text-xs">
          Ask for a page in the chat and it appears here — a project of HTML
          files needs no command. Only one that runs its own dev server does.
        </p>
        <Button
          size="sm"
          variant="ghost"
          className="text-muted-foreground hover:text-foreground"
          onClick={() => openProjectSettings(projectId, "commands")}
        >
          Set a start command
        </Button>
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
        {problem}
      </div>
    );
  }

  // Serving already, so there is nothing to start — and stopping it is
  // offered from the preview's own toolbar, which can reach a server this
  // window did not start.
  if (plan.serving) {
    return (
      <div className="flex flex-col items-center gap-1.5">
        <Button size="sm" variant="outline" disabled={busy} onClick={() => void stop()}>
          <Square className="size-3.5" strokeWidth={1.5} />
          {busy ? "Stopping…" : "Stop the app"}
        </Button>
        <p className="text-muted-foreground font-mono text-xs">{plan.command}</p>
        {problem}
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
        {problem}
      </div>
    );
  }

  return (
    <div className="flex flex-col items-center gap-1.5">
      <Button size="sm" variant="outline" onClick={() => setConfirming(true)}>
        <Play className="size-3.5" strokeWidth={1.5} />
        Start the app
      </Button>
      {problem}
    </div>
  );
}

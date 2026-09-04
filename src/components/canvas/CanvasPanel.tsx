import { useCallback, useEffect, useRef, useState } from "react";
import { ExternalLink, Monitor, RotateCw, Square, X } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { StartProjectButton } from "@/components/canvas/StartProjectButton";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { PREVIEW_POLL_MS } from "@/lib/constants";
import * as ipc from "@/lib/ipc";
import { useActiveProject } from "@/store/useProjectStore";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * The viewport width the preview always renders at.
 *
 * A responsive site chooses its layout from the viewport it is given, so a
 * frame sized to the pane would show the mobile design whenever the pane is
 * narrow. This width is what the frame reports instead, so the desktop layout
 * is what gets shown.
 *
 * 1000 is a deliberate choice of the user's, narrow enough that the pane
 * reaches it without scaling at ordinary window sizes — a scaled frame is a
 * slightly blurred one. Note it sits just under Tailwind's `lg` (1024) and
 * Bootstrap's `xl` (1200), so a layout gated on those shows its tablet form
 * here; anything from `md` (768) up still reads as desktop.
 */
const DESKTOP_PREVIEW_WIDTH = 1000;

/**
 * Mirrors `is_http_url` in `src-tauri/src/ipc/open.rs`. The app URL is
 * free-form user input, and an iframe `src` never passes through the Rust
 * validator, so a `javascript:` value would run inside DevAssist's own webview.
 * Split on the scheme separator rather than testing a prefix, so `https:/@x`
 * is rejected and `HTTPS://` is accepted.
 */
function isHttpUrl(url: string): boolean {
  const separator = url.indexOf("://");
  if (separator === -1) return false;
  const scheme = url.slice(0, separator).toLowerCase();
  const rest = url.slice(separator + 3);
  return rest.length > 0 && (scheme === "http" || scheme === "https");
}

/**
 * The live preview of the running project, beside the chat.
 *
 * It shows a page; it does not drive one. Nothing here reads or scripts the
 * framed document — AGENTS.md section 3 puts browser automation and DOM
 * inspection out of scope, and the frame is cross-origin besides.
 *
 * The address comes from one of two places. A project with a dev server
 * announces its own, and the START stage saves it. A hand-written HTML and CSS
 * project has no server to announce anything, so the app serves it — see
 * `src-tauri/src/preview.rs` — for as long as this pane is open.
 */
export function CanvasPanel() {
  const project = useActiveProject();
  const closeCanvas = useLayoutStore((s) => s.closeCanvas);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);

  const [loading, setLoading] = useState(true);
  /** `null` until the first check answers, so "down" is never claimed early. */
  const [reachable, setReachable] = useState<boolean | null>(null);
  /** `null` until the headers have been read. */
  const [framing, setFraming] = useState<ipc.Framing | null>(null);
  /** What the built-in static server could do, for a project with no address. */
  const [served, setServed] = useState<ipc.StaticPreview | null>(null);
  /** Bumped to remount the frame, which is the only way to force a reload of
   *  a cross-origin page. */
  const [reloadKey, setReloadKey] = useState(0);
  /** Whether the address answers at all — a server the app cannot stop still
   *  serves the preview, and saying "not running" would be wrong. */
  const [serverServing, setServerServing] = useState(false);
  const [stopping, setStopping] = useState(false);
  /** The frame area, measured so a narrow pane can be scaled down to fit. */
  const frameArea = useRef<HTMLDivElement>(null);
  const [paneWidth, setPaneWidth] = useState(0);

  const projectId = project?.id ?? null;
  const appUrl = project?.appUrl?.trim() ?? "";
  // The project's own address wins. A framework project — React, Next,
  // Angular, Vue — runs its own dev server and its port is detected into
  // `appUrl`, so it previews there. The static server below is only for a
  // project that announces no address, and its URL is never preferred over
  // one the project or the user provided.
  const url = appUrl || served?.url || "";
  const valid = url.length > 0 && isHttpUrl(url);
  /**
   * What the frame is actually pointed at.
   *
   * Every static project is served from the same address, so switching from
   * one to another leaves the URL byte-identical and the webview reuses the
   * page it already has — the preview kept showing the previous project while
   * that same address, opened in a browser, served the new one. Remounting the
   * frame is not enough on its own: an unchanged `src` can still be answered
   * from cache.
   *
   * So the address the frame is given carries the project and the reload
   * counter. The server ignores the query, and it changes on exactly the two
   * occasions the frame must refetch: a different project, and an explicit
   * reload.
   *
   * Only for the app's own static server. A project that announces its own
   * address is left exactly as it is, since a dev server may care what is
   * appended to its URLs.
   */
  const frameUrl = !appUrl && served?.url ? `${url}${url.includes("?") ? "&" : "?"}devassist=${projectId ?? 0}-${reloadKey}` : url;

  /**
   * Bumped to ask the static server again.
   *
   * Whether a project has a page to serve is a fact about its files, and that
   * changes: applying a change is what creates `index.html` for a project that
   * had nothing. Asking once on mount answered "there is no index.html" and
   * cached it, so a hand-written HTML project stayed on the empty state
   * showing a start command it does not need.
   */
  const [serveAttempt, setServeAttempt] = useState(0);

  // A project that announces its own address is left to do so. One that does
  // not is served here.
  //
  // The server deliberately outlives this pane. It used to be stopped on
  // unmount, which made closing the preview kill it: reopening bound a fresh
  // random port, so the address changed on every open, and any tab the user
  // had opened on the old one was dead. `serve` already returns the running
  // server's address for an unchanged root, so leaving it up is what makes
  // reopening cheap and the URL stable. It is stopped when the project
  // changes, or by the Stop control.
  //
  // Which project was last asked for is tracked in a ref rather than by an
  // effect cleanup: a cleanup also runs on unmount, and this pane unmounts
  // whenever the preview is closed, which would stop the server on close and
  // churn the port on reopen.
  const servedProject = useRef<number | null>(null);
  useEffect(() => {
    if (projectId === null || appUrl) {
      setServed(null);
      return;
    }
    let live = true;
    // Discard the previous project's address before asking for this one.
    //
    // Without this the pane went on showing the old address for the moment
    // between the switch and the new one arriving — and because the frame's
    // key had already changed, it remounted onto that stale address and never
    // remounted again once the real one came back. The result was a preview
    // that visibly reloaded and still showed the previous project's page.
    setServed(null);
    // Stop the outgoing project's server before binding this one, and wait
    // for it. Both projects want the same port, so starting first left the
    // old server still holding it and the new one fell back to an arbitrary
    // free port — the address changed on every switch, which is exactly what
    // the fixed port exists to avoid. Released first, the port is free and
    // the new project gets it.
    const previous = servedProject.current;
    servedProject.current = projectId;
    void (async () => {
      if (previous !== null && previous !== projectId) {
        await ipc.stopPreviewServer(previous).catch(() => {});
      }
      if (!live) return;
      try {
        const result = await ipc.startPreviewServer(projectId);
        if (live) setServed(result);
      } catch (e) {
        if (live) setServed({ url: null, reason: ipc.describeError(e) });
      }
    })();
    return () => {
      live = false;
    };
  }, [projectId, appUrl, serveAttempt]);

  // Anything that changes the project's files changes which page is served,
  // so all three are watched rather than only the first.
  //
  // A run may have written the file that makes the project servable. A
  // timeline move — or the older checkpoint revert — may have taken it away
  // again: reverting the change that added `index.html` left the preview still
  // pointed at it, showing a page that no longer exists while the project's
  // real entry was `landing-page.html` all along.
  useEffect(() => {
    const recheck = () => setServeAttempt((n) => n + 1);
    const unlisten = [
      ipc.onRunComplete(({ status }) => {
        if (status === "succeeded") recheck();
      }),
      ipc.onTimelineMoved(recheck),
      ipc.onRunState(({ state }) => {
        if (state === "reverted") recheck();
      }),
    ];
    return () => {
      for (const pending of unlisten) void pending.then((off) => off());
    };
  }, []);

  const check = useCallback(async () => {
    if (!valid) return;
    try {
      setReachable(await ipc.checkAppUrl(url));
    } catch {
      // A refused connection is a normal state here, not a fault to report.
      setReachable(false);
    }
  }, [url, valid]);

  // A dev server can stop at any time, and a frame that has already painted
  // would otherwise show that page for as long as the pane stayed open.
  //
  // `reachable` is reset to `null` whenever the address changes, not only when
  // it becomes invalid. Without that, the previous address's answer was shown
  // against the new one: a preview reopened on a new port kept the `false`
  // from the old dead port and claimed nothing was running, while that exact
  // URL served the page correctly in a browser. `null` means "not yet asked",
  // which is the honest state until the first probe returns.
  useEffect(() => {
    setReachable(null);
    if (!valid) return;
    void check();
    const timer = setInterval(() => void check(), PREVIEW_POLL_MS);
    return () => clearInterval(timer);
    // `projectId` too: two static projects share one address, so `url` alone
    // does not change on a switch and the previous project's answer would
    // stand unre-probed.
  }, [check, valid, url, projectId]);

  // A start command that has just come up is the one moment the answer changes
  // faster than the poll would notice.
  useEffect(() => {
    if (!valid) return;
    const unlisten = ipc.onRunComplete(({ status }) => {
      if (status === "succeeded") void check();
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [check, valid]);

  // Reset on the project as well as the address. Whose headers were read is
  // part of the answer, and two static projects share one address — so keying
  // on `url` alone carried the previous project's verdict across the switch.
  useEffect(() => setFraming(null), [url, projectId]);

  // The frame remounts when the project changes, so the loading hint belongs
  // back on screen until the new page reports it has painted.
  useEffect(() => setLoading(true), [projectId]);

  useEffect(() => {
    if (!valid || reachable !== true || framing !== null) return;
    let live = true;
    void ipc
      .checkAppFraming(url)
      .then((result) => live && setFraming(result))
      // An unanswered check is not a refusal; let the frame try.
      .catch(() => live && setFraming({ allowed: true, refusedBy: null }));
    return () => {
      live = false;
    };
  }, [url, valid, reachable, framing]);

  // Whether a server is ours to stop is a fact about this app's process
  // table, not about the address answering: a server someone started in a
  // terminal is not ours to kill, and its absence here says so.
  const refreshServerState = useCallback(async () => {
    if (projectId === null) {
      setServerServing(false);
      return;
    }
    try {
      const plan = await ipc.projectStartPlan(projectId);
      setServerServing(plan.serving);
    } catch {
      setServerServing(false);
    }
  }, [projectId]);

  useEffect(() => {
    void refreshServerState();
    const timer = setInterval(() => void refreshServerState(), PREVIEW_POLL_MS);
    return () => clearInterval(timer);
  }, [refreshServerState]);

  async function stopServer() {
    if (projectId === null) return;
    setStopping(true);
    try {
      await ipc.stopProject(projectId);
    } finally {
      setStopping(false);
      void refreshServerState();
      void check();
    }
  }

  function reload() {
    setLoading(true);
    setReloadKey((key) => key + 1);
    void check();
  }

  const showing = valid && reachable === true && framing?.allowed !== false;

  // Wide enough for the desktop layout: use the pane's width unscaled, so the
  // frame fills it and no background shows beside the page. Narrower: render
  // at the desktop width and scale that down to fit.
  const wideEnough = paneWidth >= DESKTOP_PREVIEW_WIDTH;
  const frameWidth = wideEnough ? "100%" : DESKTOP_PREVIEW_WIDTH;
  const scale = wideEnough || paneWidth === 0 ? 1 : paneWidth / DESKTOP_PREVIEW_WIDTH;

  // A pane already wide enough for the desktop layout needs no scaling: the
  // frame takes the pane's own width, exactly as a browser window would. Only
  // a narrower pane is scaled, and never magnified.
  useEffect(() => {
    const element = frameArea.current;
    if (!element) return;
    const observer = new ResizeObserver(([entry]) => {
      setPaneWidth(entry.contentRect.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [showing]);

  return (
    <section aria-label="Preview" className="bg-background flex h-full min-w-0 flex-col">
      <div className="bg-inspector-toolbar border-border flex h-11 shrink-0 items-center border-b px-3">
        <div className="min-w-0">
          <p className="text-foreground text-ui font-medium">Preview</p>
          <p className="text-muted-foreground truncate text-xs" title={url || undefined}>
            {url || "No app URL set"}
          </p>
        </div>

        {/*
          The app's own Tooltip, not the native `title` attribute. A native
          tooltip is drawn by the platform and cannot be styled, so it stayed
          dark on a light theme — `color-scheme` is set both ways and
          WebKitGTK ignores it here. Anything the user sees has to come from a
          surface this app paints.
        */}
        <div className="ml-auto flex items-center gap-0.5">
          {/*
            Shown whenever the address is answering, not only when this run of
            the app started the server. The app's process table is in memory and
            is lost on restart, so a server it launched earlier became
            unstoppable and the button disappeared — which read as the control
            having been taken away. `stop_project` now finds the owner from the
            port, so there is one state here rather than two.
          */}
          {serverServing && (
            <IconButton
              icon={Square}
              iconClassName="size-3.5"
              // Enabled whenever something is serving, whether this window
              // started it or not: the owning process is found from the port,
              // so a server left from before a restart is stoppable too.
              label={stopping ? "Stopping…" : "Stop the app"}
              disabled={stopping}
              onClick={() => void stopServer()}
            />
          )}
          <IconButton
            icon={RotateCw}
            iconClassName="size-3.5"
            label="Reload preview"
            // Enabled whenever there is an address to try. Disabling it while
            // nothing answers removed the one control that re-checks, which is
            // exactly what a user reaches for after starting the server.
            disabled={!valid}
            onClick={reload}
          />
          <IconButton
            icon={ExternalLink}
            // Also gated on something answering, not just on the address being
            // a well-formed one. A valid URL with a stopped server sends the
            // browser to a connection-refused page, which reads as the app
            // being broken rather than as the server being off.
            label={
              reachable === true
                ? "Open in browser"
                : "Start the app to open it in a browser"
            }
            disabled={!valid || reachable !== true}
            onClick={() => void ipc.openAppUrl(url)}
          />
          <IconButton icon={X} label="Close preview" onClick={closeCanvas} />
        </div>
      </div>

      <div ref={frameArea} className="relative min-h-0 flex-1 overflow-hidden">
        {!project ? (
          <EmptyState
            icon={Monitor}
            title="No project selected"
            description="Choose a project to preview the site it serves."
          />
        ) : url.length === 0 ? (
          <EmptyState
            icon={Monitor}
            title="Nothing to preview yet"
            description={
              served?.reason ??
              "Add the address your project serves on, and the preview will show it here."
            }
            action={
              <StartProjectButton
                projectId={project.id}
                configuredUrl={appUrl || undefined}
                // A project served as static files needs no start command, so
                // the button must not ask for one. Retrying is what the user
                // reaches for after adding a page by hand, and costs a
                // directory read.
                onRecheck={() => setServeAttempt((n) => n + 1)}
                onStarted={() => {
                  setReloadKey((key) => key + 1);
                  void check();
                  void refreshServerState();
                }}
              />
            }
          />
        ) : !valid ? (
          <EmptyState
            icon={Monitor}
            title="That app URL cannot be shown"
            description="The preview only opens http:// and https:// addresses."
            action={
              <Button size="sm" variant="outline" onClick={() => openProjectSettings(project.id, "general")}>
                Change the app URL
              </Button>
            }
          />
        ) : reachable === false ? (
          <EmptyState
            icon={Monitor}
            title="Nothing is running at that address"
            description="Start the app to see it here."
            action={
              <div className="flex flex-col items-center gap-2">
                <StartProjectButton
                  projectId={project.id}
                  configuredUrl={appUrl || undefined}
                  onStarted={() => {
                    setReloadKey((key) => key + 1);
                    void check();
                    void refreshServerState();
                  }}
                />
                <Button size="sm" variant="ghost" onClick={() => void check()}>
                  Try again
                </Button>
              </div>
            }
          />
        ) : reachable === null ? (
          <EmptyState icon={Monitor} title="Checking the address…" />
        ) : framing?.allowed === false ? (
          <EmptyState
            icon={Monitor}
            title="This page will not open in a frame"
            description={`The server sends ${framing.refusedBy}, which tells the browser to refuse. Open it in your browser instead.`}
            action={
              <Button size="sm" variant="outline" onClick={() => void ipc.openAppUrl(url)}>
                Open in browser
              </Button>
            }
          />
        ) : (
          <>
            {/* The frame is laid out at a desktop width and scaled down to fit
                the pane, rather than being given the pane's own width. A site's
                media queries answer to the viewport it is rendered in, so a
                narrow pane would put a responsive site into its tablet or
                mobile layout — a hamburger menu instead of the real navigation.
                Scaling shows the desktop design at every pane width, which is
                the one being worked on. */}
            <div
              className="absolute top-0 left-0 origin-top-left"
              style={{
                width: frameWidth,
                // The box is laid out at full size and then scaled, so its
                // height must be the pane's divided by the scale for the
                // scaled result to fill the pane exactly.
                height: `${100 / scale}%`,
                transform: `scale(${scale})`,
              }}
            >
              <iframe
                // Keyed by project as well as by the reload counter.
                //
                // Two static projects are served from the same address, so
                // switching between them leaves `src` byte-identical and React
                // keeps the existing frame — which goes on showing the
                // previous project's page until the user presses Reload. The
                // project id is part of what the frame is showing, so it
                // belongs in the frame's identity. A framework project never
                // showed this because its own port differs, which changes
                // `src` and remounts the frame anyway.
                key={`${projectId ?? "none"}:${reloadKey}`}
                src={frameUrl}
                title="Project preview"
                // No `allow-top-navigation`: a framed page must not be able to
                // navigate DevAssist's own webview away from the app. The rest is
                // what an ordinary page needs to work, and `allow-same-origin`
                // grants nothing here — the frame is cross-origin to this app.
                sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-modals"
                className="block h-full w-full border-0 bg-white"
                onLoad={() => setLoading(false)}
              />
            </div>
            {loading && (
              <p className="text-muted-foreground bg-card border-border border shadow-sm absolute top-2 left-1/2 -translate-x-1/2 rounded-md px-2 py-1 text-xs">
                Loading preview…
              </p>
            )}
          </>
        )}
      </div>
    </section>
  );
}

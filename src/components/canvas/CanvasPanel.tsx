import { useCallback, useEffect, useState } from "react";
import { ExternalLink, Monitor, RotateCw, X } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import { PREVIEW_POLL_MS } from "@/lib/constants";
import * as ipc from "@/lib/ipc";
import { useActiveProject } from "@/store/useProjectStore";
import { useLayoutStore } from "@/store/useLayoutStore";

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

  const projectId = project?.id ?? null;
  const appUrl = project?.appUrl?.trim() ?? "";
  const url = appUrl || served?.url || "";
  const valid = url.length > 0 && isHttpUrl(url);

  // A project that announces its own address is left to do so. One that does
  // not is served here, and stops being served when this pane goes away.
  useEffect(() => {
    if (projectId === null || appUrl) {
      setServed(null);
      return;
    }
    let live = true;
    void ipc
      .startPreviewServer(projectId)
      .then((result) => live && setServed(result))
      .catch((e) => live && setServed({ url: null, reason: ipc.describeError(e) }));
    return () => {
      live = false;
      void ipc.stopPreviewServer(projectId);
    };
  }, [projectId, appUrl]);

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
  useEffect(() => {
    if (!valid) {
      setReachable(null);
      return;
    }
    void check();
    const timer = setInterval(() => void check(), PREVIEW_POLL_MS);
    return () => clearInterval(timer);
  }, [check, valid]);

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

  // Whose headers were read is part of the answer, so a new address discards it.
  useEffect(() => setFraming(null), [url]);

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

  function reload() {
    setLoading(true);
    setReloadKey((key) => key + 1);
    void check();
  }

  const showing = valid && reachable === true && framing?.allowed !== false;

  return (
    <section aria-label="Preview" className="bg-background flex h-full min-w-0 flex-col">
      <div className="bg-inspector-toolbar border-border flex h-11 shrink-0 items-center border-b px-3">
        <div className="min-w-0">
          <p className="text-foreground text-ui font-medium">Preview</p>
          <p className="text-muted-foreground truncate text-xs" title={url || undefined}>
            {url || "No app URL set"}
          </p>
        </div>

        <div className="ml-auto flex items-center gap-0.5">
          <Button
            variant="ghost"
            size="icon"
            className="text-muted-foreground size-7"
            onClick={reload}
            disabled={!showing}
            aria-label="Reload preview"
            title="Reload preview"
          >
            <RotateCw className="size-3.5" />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            className="text-muted-foreground size-7"
            onClick={() => void ipc.openAppUrl(url)}
            disabled={!valid}
            aria-label="Open in browser"
            title="Open in browser"
          >
            <ExternalLink className="size-3.5" />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            className="text-muted-foreground size-7"
            onClick={closeCanvas}
            aria-label="Close preview"
            title="Close preview"
          >
            <X className="size-3.5" />
          </Button>
        </div>
      </div>

      <div className="relative min-h-0 flex-1">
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
              <Button size="sm" variant="outline" onClick={() => openProjectSettings(project.id, "general")}>
                Set the app URL
              </Button>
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
            description="Start the project, or apply a change and let the run start it for you."
            action={
              <Button size="sm" variant="outline" onClick={() => void check()}>
                Try again
              </Button>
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
            <iframe
              key={reloadKey}
              src={url}
              title="Project preview"
              // No `allow-top-navigation`: a framed page must not be able to
              // navigate DevAssist's own webview away from the app. The rest is
              // what an ordinary page needs to work, and `allow-same-origin`
              // grants nothing here — the frame is cross-origin to this app.
              sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-modals"
              className="block h-full w-full border-0 bg-white"
              onLoad={() => setLoading(false)}
            />
            {loading && (
              <p className="text-muted-foreground bg-background/80 absolute top-2 left-1/2 -translate-x-1/2 rounded-md px-2 py-1 text-xs">
                Loading preview…
              </p>
            )}
          </>
        )}
      </div>
    </section>
  );
}

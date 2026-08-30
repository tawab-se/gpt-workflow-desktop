import { useCallback, useEffect, useState } from "react";
import { Monitor, X } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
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
 * Deliberately plain: one address check when the pane opens, so a stopped
 * server gets an honest message instead of a blank frame. No polling, no
 * automatic reloading. Hot reload already refreshes the page on a change, and
 * the client asked for a preview screen rather than a browser.
 */
export function CanvasPanel() {
  const project = useActiveProject();
  const closeCanvas = useLayoutStore((s) => s.closeCanvas);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);

  const [loading, setLoading] = useState(true);
  /** `null` until the first check answers, so "down" is never claimed early. */
  const [reachable, setReachable] = useState<boolean | null>(null);

  const url = project?.appUrl?.trim() ?? "";
  const valid = url.length > 0 && isHttpUrl(url);

  const check = useCallback(async () => {
    if (!valid) return;
    try {
      setReachable(await ipc.checkAppUrl(url));
    } catch {
      // A refused connection is a normal state here, not a fault to report.
      setReachable(false);
    }
  }, [url, valid]);

  useEffect(() => {
    if (!valid) {
      setReachable(null);
      return;
    }
    void check();
  }, [check, valid]);

  // A start command that has just come up is the one moment the answer here
  // reliably changes, so re-check then rather than polling for it.
  useEffect(() => {
    if (!valid) return;
    const unlisten = ipc.onRunComplete(({ status }) => {
      if (status === "succeeded") void check();
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [check, valid]);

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
            title="No app URL set"
            description="Add the address your project serves on, and the preview will show it here."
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
        ) : (
          <>
            <iframe
              src={url}
              title="Project preview"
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

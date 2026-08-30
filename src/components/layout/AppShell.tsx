import { useRef } from "react";

import { CanvasPanel } from "@/components/canvas/CanvasPanel";
import { CentreColumn } from "@/components/layout/CentreColumn";
import { Rail } from "@/components/layout/Rail";
import { SidePanel } from "@/components/layout/SidePanel";
import { TopBar } from "@/components/layout/TopBar";
import { AppSettingsWindow } from "@/components/settings/AppSettingsWindow";
import { ProjectSettingsWindow } from "@/components/settings/ProjectSettingsWindow";
import { ImportProjectDialog } from "@/components/projects/ImportProjectDialog";
import {
  ResizableGroup,
  ResizableHandle,
  ResizablePanel,
} from "@/components/ui/resizable";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  CANVAS_WIDTH_MAX,
  CANVAS_WIDTH_MIN,
  CENTRE_WIDTH_MIN,
  INSPECTOR_EXPANDED_MAX,
  INSPECTOR_EXPANDED_WIDTH,
  PANEL_WIDTH_MAX,
  PANEL_WIDTH_MIN,
  RAIL_COLLAPSED_WIDTH,
  RAIL_WIDTH_MAX,
  RAIL_WIDTH_MIN,
} from "@/lib/constants";
import { useShortcuts } from "@/hooks/useShortcuts";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * The permanent frame of AGENTS.md section 20: top bar, rail, centre column,
 * collapsible tabbed panel. Everything else renders into it.
 *
 * The three minimum widths add up to less than the 900 px minimum window in
 * `tauri.conf.json`, so the layout has somewhere to go before it has to
 * overflow.
 */
export function AppShell() {
  useShortcuts();

  const railCollapsed = useLayoutStore((s) => s.railCollapsed);
  const panelOpen = useLayoutStore((s) => s.panelOpen);
  const inspectorExpanded = useLayoutStore((s) => s.inspectorExpanded);
  const railWidth = useLayoutStore((s) => s.railWidth);
  const panelWidth = useLayoutStore((s) => s.panelWidth);
  const setWidths = useLayoutStore((s) => s.setWidths);
  const canvasOpen = useLayoutStore((s) => s.canvasOpen);
  const canvasWidth = useLayoutStore((s) => s.canvasWidth);
  const setCanvasWidth = useLayoutStore((s) => s.setCanvasWidth);

  // Pixel sizes arrive per-panel on every frame of a drag; the group reports
  // once the drag ends and says whether a person caused it. Committing on the
  // latter keeps a window resize from silently rewriting the saved widths.
  const railPx = useRef(railWidth);
  const panelPx = useRef(panelWidth);
  const canvasPx = useRef(canvasWidth);

  return (
    <TooltipProvider>
      <div className="bg-background text-foreground flex h-full flex-col">
        <TopBar />

        <div className="relative flex min-h-0 flex-1">
          {railCollapsed && (
            <div
              className="border-border shrink-0 border-r"
              style={{ width: RAIL_COLLAPSED_WIDTH }}
            >
              <Rail />
            </div>
          )}

          <ResizableGroup
            orientation="horizontal"
            className="min-w-0 flex-1"
            onLayoutChanged={(_layout, meta) => {
              if (meta.isUserInteraction) {
                setWidths(Math.round(railPx.current), Math.round(panelPx.current));
                // Only meaningful while the pane is mounted; when it is closed
                // the ref holds a stale value that must not be written back.
                if (canvasOpen) setCanvasWidth(Math.round(canvasPx.current));
              }
            }}
          >
            {!railCollapsed && (
              <ResizablePanel
                id="rail"
                defaultSize={railWidth}
                minSize={RAIL_WIDTH_MIN}
                maxSize={RAIL_WIDTH_MAX}
                onResize={(size) => {
                  railPx.current = size.inPixels;
                }}
              >
                <Rail />
              </ResizablePanel>
            )}
            {!railCollapsed && <ResizableHandle />}

            <ResizablePanel id="centre" minSize={CENTRE_WIDTH_MIN}>
              <CentreColumn />
            </ResizablePanel>

            {canvasOpen && <ResizableHandle />}
            {canvasOpen && (
              <ResizablePanel
                id="canvas"
                defaultSize={canvasWidth}
                minSize={CANVAS_WIDTH_MIN}
                maxSize={CANVAS_WIDTH_MAX}
                onResize={(size) => {
                  canvasPx.current = size.inPixels;
                }}
              >
                <CanvasPanel />
              </ResizablePanel>
            )}

            {panelOpen && <ResizableHandle />}
            {panelOpen && (
              <ResizablePanel
                id="panel"
                // Expand widens the inspector within the split so the diff has
                // room; the centre chat column shrinks to its minimum but stays
                // fully visible, and the left rail is untouched. Collapsing
                // restores the user's chosen width.
                key={inspectorExpanded ? "panel-expanded" : "panel-docked"}
                defaultSize={inspectorExpanded ? INSPECTOR_EXPANDED_WIDTH : panelWidth}
                minSize={PANEL_WIDTH_MIN}
                maxSize={inspectorExpanded ? INSPECTOR_EXPANDED_MAX : PANEL_WIDTH_MAX}
                onResize={(size) => {
                  if (!inspectorExpanded) panelPx.current = size.inPixels;
                }}
              >
                <SidePanel />
              </ResizablePanel>
            )}
          </ResizableGroup>

        </div>

        {/* The two settings windows (UX change U1) read their open state
            from the layout store, so nothing here re-renders when they open. */}
        <AppSettingsWindow />
        <ProjectSettingsWindow />
        <ImportProjectDialog />
      </div>
    </TooltipProvider>
  );
}

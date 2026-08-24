import { useRef } from "react";

import { CentreColumn } from "@/components/layout/CentreColumn";
import { Rail } from "@/components/layout/Rail";
import { SidePanel } from "@/components/layout/SidePanel";
import { TopBar } from "@/components/layout/TopBar";
import { SettingsDialog } from "@/components/SettingsDialog";
import {
  ResizableGroup,
  ResizableHandle,
  ResizablePanel,
} from "@/components/ui/resizable";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  CENTRE_WIDTH_MIN,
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
  const railWidth = useLayoutStore((s) => s.railWidth);
  const panelWidth = useLayoutStore((s) => s.panelWidth);
  const setWidths = useLayoutStore((s) => s.setWidths);

  // Pixel sizes arrive per-panel on every frame of a drag; the group reports
  // once the drag ends and says whether a person caused it. Committing on the
  // latter keeps a window resize from silently rewriting the saved widths.
  const railPx = useRef(railWidth);
  const panelPx = useRef(panelWidth);

  return (
    <TooltipProvider>
      <div className="bg-background text-foreground flex h-full flex-col">
        <TopBar />

        <div className="flex min-h-0 flex-1">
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

            {panelOpen && <ResizableHandle />}
            {panelOpen && (
              <ResizablePanel
                id="panel"
                defaultSize={panelWidth}
                minSize={PANEL_WIDTH_MIN}
                maxSize={PANEL_WIDTH_MAX}
                onResize={(size) => {
                  panelPx.current = size.inPixels;
                }}
              >
                <SidePanel />
              </ResizablePanel>
            )}
          </ResizableGroup>
        </div>

        <SettingsDialogHost />
      </div>
    </TooltipProvider>
  );
}

/** Kept separate so opening Settings does not re-render the whole shell. */
function SettingsDialogHost() {
  const open = useLayoutStore((s) => s.settingsOpen);
  const setOpen = useLayoutStore((s) => s.setSettingsOpen);
  return <SettingsDialog open={open} onOpenChange={setOpen} />;
}

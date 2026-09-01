import { FileDiff, Gauge, History, MessageSquare, ScrollText, Settings } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { useLayoutStore, type PanelTab } from "@/store/useLayoutStore";

type Destination = "chat" | "diff" | "usage" | "runs" | "logs";

const USER_DESTINATIONS: Array<{
  id: Destination;
  label: string;
  icon: typeof MessageSquare;
  tab?: PanelTab;
}> = [
  { id: "chat", label: "Chat", icon: MessageSquare },
  { id: "diff", label: "Review changes", icon: FileDiff, tab: "diff" },
];

const DEV_DESTINATIONS: typeof USER_DESTINATIONS = [
  { id: "runs", label: "Runs", icon: History, tab: "runs" },
  { id: "logs", label: "Logs", icon: ScrollText, tab: "logs" },
];

// Usage lives in the settings window, not the inspector: it reports what the
// API key has spent across every project, and the key is configured there. It
// still gets a rail button — spend is worth reaching in one click — but the
// button opens settings on that section rather than a panel tab.
const USAGE_DESTINATION: typeof USER_DESTINATIONS = [
  { id: "usage", label: "Usage", icon: Gauge },
];

// Runs and Logs stay dev-only diagnostics; Usage is a real user-facing
// destination and always renders last, directly below whichever of those
// are visible in this build.
const DESTINATIONS = [
  ...USER_DESTINATIONS,
  ...(import.meta.env.DEV ? DEV_DESTINATIONS : []),
  ...USAGE_DESTINATION,
];

/** Permanent app-level navigation. The adjacent conversation pane may collapse; this never does. */
export function UtilityRail() {
  const panelOpen = useLayoutStore((state) => state.panelOpen);
  const panelTab = useLayoutStore((state) => state.panelTab);
  const closeInspector = useLayoutStore((state) => state.closeInspector);
  const openInspector = useLayoutStore((state) => state.openInspector);
  const openAppSettings = useLayoutStore((state) => state.openAppSettings);

  const active: Destination = panelOpen && DESTINATIONS.some(({ id }) => id === panelTab)
    ? (panelTab as Destination)
    : "chat";

  return (
    <div className="bg-nav-rail border-border flex h-full w-12 shrink-0 flex-col items-center border-r py-2">
      <div
        className="bg-primary/15 text-primary mb-3 grid size-8 place-items-center rounded-lg font-mono text-[11px] font-semibold"
        aria-label="DevAssist"
        title="DevAssist"
      >
        DL
      </div>

      <nav className="flex flex-col gap-1" aria-label="Application">
        {DESTINATIONS.map(({ id, label, icon: Icon, tab }) => (
          <Tooltip key={id}>
            <TooltipTrigger asChild>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={label}
                className={cn(
                  "relative size-9 text-muted-foreground hover:bg-hover-surface hover:text-foreground",
                  active === id && "bg-selected-surface text-foreground",
                )}
                onClick={() => {
                  if (id === "usage") openAppSettings("usage");
                  else if (tab) openInspector(tab);
                  else closeInspector();
                }}
              >
                {active === id && (
                  <span className="bg-primary absolute inset-y-2 left-0 w-0.5 rounded-r-full" />
                )}
                <Icon className="size-4" strokeWidth={1.5} />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="right">{label}</TooltipContent>
          </Tooltip>
        ))}
      </nav>

      <div className="mt-auto">
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-9 text-muted-foreground hover:bg-hover-surface hover:text-foreground"
              aria-label="App settings"
              onClick={() => openAppSettings()}
            >
              <Settings className="size-4" strokeWidth={1.5} />
            </Button>
          </TooltipTrigger>
          <TooltipContent side="right">App settings</TooltipContent>
        </Tooltip>
      </div>
    </div>
  );
}

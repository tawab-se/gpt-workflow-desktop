import { ChevronRight, ExternalLink, PanelLeft, PanelRight, Settings } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useActiveProject } from "@/store/useProjectStore";

/**
 * The 44 px top bar: rail toggle, breadcrumb, then the three right-aligned
 * controls.
 *
 * Open App is disabled here and becomes live in Phase 5, when a run has
 * actually started something to open. It calls `open_app_url`, which validates
 * the scheme in Rust (sections 19 and 22).
 */
export function TopBar() {
  const railCollapsed = useLayoutStore((s) => s.railCollapsed);
  const toggleRail = useLayoutStore((s) => s.toggleRail);
  const panelOpen = useLayoutStore((s) => s.panelOpen);
  const togglePanel = useLayoutStore((s) => s.togglePanel);
  const setSettingsOpen = useLayoutStore((s) => s.setSettingsOpen);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const project = useActiveProject();

  return (
    <header className="border-border flex h-11 shrink-0 items-center gap-2 border-b px-2">
      <IconButton
        icon={PanelLeft}
        label={railCollapsed ? "Show the rail" : "Hide the rail"}
        hint="Ctrl+B"
        onClick={toggleRail}
      />

      <nav className="flex min-w-0 items-center gap-1 text-ui">
        {project ? (
          <button
            type="button"
            onClick={() => openProjectSettings(project.id)}
            className="text-foreground hover:underline truncate font-medium"
            title="Project settings"
          >
            {project.name}
          </button>
        ) : (
          <span className="text-foreground truncate font-medium">DevLoop</span>
        )}
        <ChevronRight
          className="text-muted-foreground size-4 shrink-0"
          strokeWidth={1.5}
        />
        <span className="text-muted-foreground truncate">No conversation</span>
      </nav>

      <div className="ml-auto flex shrink-0 items-center gap-1">
        <Tooltip>
          <TooltipTrigger asChild>
            <span className="block">
              <Button
                size="sm"
                disabled
                title="Enabled after a successful run"
                className="h-7"
              >
                <ExternalLink className="size-4" strokeWidth={1.5} />
                Open App
              </Button>
            </span>
          </TooltipTrigger>
          <TooltipContent>Enabled after a successful run</TooltipContent>
        </Tooltip>

        <IconButton
          icon={PanelRight}
          label={panelOpen ? "Hide the side panel" : "Show the side panel"}
          hint="Ctrl+."
          onClick={togglePanel}
        />
        <IconButton
          icon={Settings}
          label="Settings"
          hint="Ctrl+,"
          onClick={() => setSettingsOpen(true)}
        />
      </div>
    </header>
  );
}

function IconButton({
  icon: Icon,
  label,
  hint,
  onClick,
}: {
  icon: typeof Settings;
  label: string;
  hint: string;
  onClick: () => void;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className="text-muted-foreground hover:text-foreground size-7 shrink-0"
          aria-label={label}
          onClick={onClick}
        >
          <Icon className="size-4" strokeWidth={1.5} />
        </Button>
      </TooltipTrigger>
      <TooltipContent>
        {label} <span className="text-muted-foreground">{hint}</span>
      </TooltipContent>
    </Tooltip>
  );
}

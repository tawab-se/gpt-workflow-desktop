import { FolderOpen, MoreHorizontal, Settings2, Archive } from "lucide-react";

import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import type { Project } from "@/store/useProjectStore";
import { cn } from "@/lib/utils";

/**
 * One project row: name, and the root path in mono truncated from the left so
 * the leaf directory — the part that identifies the project — stays visible.
 *
 * The `…` menu's three items are Phase 1's (settings, open folder, archive)
 * and are disabled until it lands, rather than absent, so the row's shape does
 * not change when they become live.
 */
interface RailProjectItemProps {
  project: Project;
  active: boolean;
  collapsed: boolean;
  onSelect: (id: number) => void;
}

export function RailProjectItem({
  project,
  active,
  collapsed,
  onSelect,
}: RailProjectItemProps) {
  const initial = project.name.trim().charAt(0).toUpperCase() || "?";

  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger
          onClick={() => onSelect(project.id)}
          className={cn(
            "relative grid h-8 w-8 place-items-center rounded-md text-ui transition-colors duration-100",
            active
              ? "bg-muted text-foreground"
              : "text-muted-foreground hover:bg-muted hover:text-foreground",
          )}
        >
          {active && (
            <span className="bg-primary absolute top-1 bottom-1 -left-2 w-0.5 rounded-full" />
          )}
          {initial}
        </TooltipTrigger>
        <TooltipContent side="right">{project.name}</TooltipContent>
      </Tooltip>
    );
  }

  return (
    <div
      className={cn(
        "group relative flex h-8 items-center gap-2 rounded-md pr-1 pl-2 transition-colors duration-100",
        active ? "bg-muted" : "hover:bg-muted",
      )}
    >
      {active && (
        <span className="bg-primary absolute top-1 bottom-1 -left-1 w-0.5 rounded-full" />
      )}
      <button
        type="button"
        onClick={() => onSelect(project.id)}
        className="min-w-0 flex-1 text-left"
      >
        <span
          className={cn(
            "block truncate text-ui",
            active ? "text-foreground" : "text-muted-foreground",
          )}
        >
          {project.name}
        </span>
        <span
          dir="rtl"
          className="text-muted-foreground block truncate font-mono text-[11px]"
        >
          {project.rootPath}
        </span>
      </button>

      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label={`${project.name} actions`}
          className="text-muted-foreground hover:text-foreground grid size-6 shrink-0 place-items-center rounded-sm opacity-0 transition-opacity group-hover:opacity-100 data-[state=open]:opacity-100"
        >
          <MoreHorizontal className="size-4" strokeWidth={1.5} />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuItem disabled>
            <Settings2 strokeWidth={1.5} />
            Settings
          </DropdownMenuItem>
          <DropdownMenuItem disabled>
            <FolderOpen strokeWidth={1.5} />
            Open folder
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem disabled>
            <Archive strokeWidth={1.5} />
            Archive
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}

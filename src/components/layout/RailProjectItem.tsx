import { useState } from "react";
import { Archive, FolderOpen, MoreHorizontal, Settings2 } from "lucide-react";

import { ConfirmDeleteDialog } from "@/components/layout/ConfirmDeleteDialog";
import { RailRowCheckbox } from "@/components/layout/RailRowCheckbox";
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
import { useIsTruncated } from "@/hooks/useIsTruncated";
import * as ipc from "@/lib/ipc";
import type { Project } from "@/store/useProjectStore";
import { useProjectStore } from "@/store/useProjectStore";
import { cn } from "@/lib/utils";

/**
 * One project row: name, and the root path in mono, truncated with a single
 * trailing ellipsis as the rail narrows — plain, predictable, and never
 * ambiguous about where text was cut.
 *
 * The `…` menu's three items are Phase 1's: Settings opens the settings
 * sheet, Open folder calls the Rust-side opener, Delete confirms then
 * removes the project from the rail. "Delete" archives the project rather
 * than dropping its row — reversible by design, like every destructive
 * action in this app — but reads to the user as the delete it visibly is.
 *
 * Bulk selection (checkbox on hover, or always once any row in the section
 * is checked) layers on top without touching the click-to-open behavior:
 * checking a row never fires `onSelect`, and the checkbox itself stops its
 * click from bubbling to the row.
 */
interface RailProjectItemProps {
  project: Project;
  active: boolean;
  collapsed: boolean;
  onSelect: (id: number) => void;
  onOpenSettings: (project: Project) => void;
  selectionMode: boolean;
  checked: boolean;
  onToggleChecked: (id: number, checked: boolean) => void;
}


export function RailProjectItem({
  project,
  active,
  collapsed,
  onSelect,
  onOpenSettings,
  selectionMode,
  checked,
  onToggleChecked,
}: RailProjectItemProps) {
  const initial = project.name.trim().charAt(0).toUpperCase() || "?";
  const { ref: nameRef, isTruncated: nameTruncated } = useIsTruncated<HTMLSpanElement>();
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);

  async function handleDelete() {
    setDeleting(true);
    await useProjectStore.getState().archive(project.id);
    setDeleting(false);
    setConfirmingDelete(false);
  }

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
        "group relative flex w-full min-w-0 items-center gap-2 rounded-md border py-2 pr-1 pl-3 transition-colors duration-100",
        active
          ? "bg-primary/10 border-primary/30"
          : "border-border/60 hover:bg-muted hover:border-border",
      )}
    >
      {active && (
        <span className="bg-primary absolute top-1.5 bottom-1.5 left-0 w-0.5 rounded-full" />
      )}
      {selectionMode && (
        <RailRowCheckbox
          checked={checked}
          onChange={(next) => onToggleChecked(project.id, next)}
          label={`Select ${project.name}`}
        />
      )}
      <button
        type="button"
        onClick={() => onSelect(project.id)}
        className="flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 text-left"
      >
        {nameTruncated ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span
                ref={nameRef}
                className={cn(
                  active ? "text-foreground" : "text-muted-foreground",
                  "block min-w-0 truncate text-ui font-medium",
                )}
              >
                {project.name}
              </span>
            </TooltipTrigger>
            <TooltipContent side="top">{project.name}</TooltipContent>
          </Tooltip>
        ) : (
          <span
            ref={nameRef}
            className={cn(
              active ? "text-foreground" : "text-muted-foreground",
              "block min-w-0 truncate text-ui font-medium",
            )}
          >
            {project.name}
          </span>
        )}
        <span className="text-muted-foreground/80 block min-w-0 truncate font-mono text-[11px]">
          {project.rootPath}
        </span>
      </button>

      {!selectionMode && (
      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label={`${project.name} actions`}
          className="text-muted-foreground hover:text-foreground focus-visible:ring-ring grid size-6 shrink-0 cursor-pointer place-items-center self-start rounded-sm opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 data-[state=open]:opacity-100"
        >
          <MoreHorizontal className="size-4" strokeWidth={1.5} />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuItem onSelect={() => onOpenSettings(project)}>
            <Settings2 strokeWidth={1.5} />
            Settings
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => void ipc.openProjectFolder(project.id)}>
            <FolderOpen strokeWidth={1.5} />
            Open folder
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            className="text-destructive focus:text-destructive"
            onSelect={() => setConfirmingDelete(true)}
          >
            <Archive strokeWidth={1.5} />
            Archive
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      )}

      <ConfirmDeleteDialog
        open={confirmingDelete}
        title={`Archive “${project.name}”?`}
        description="It will leave the rail and can be restored. Nothing on disk is deleted."
        confirmLabel="Archive"
        busy={deleting}
        onCancel={() => setConfirmingDelete(false)}
        onConfirm={() => void handleDelete()}
      />
    </div>
  );
}

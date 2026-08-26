import { useEffect, useState } from "react";
import {
  FolderPlus,
  ListChecks,
  MessageSquarePlus,
  Settings,
  SquareStack,
  Trash2,
} from "lucide-react";

import { ConfirmDeleteDialog } from "@/components/layout/ConfirmDeleteDialog";
import { RailProjectItem } from "@/components/layout/RailProjectItem";
import { RailConversationItem } from "@/components/layout/RailConversationItem";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useProjectStore } from "@/store/useProjectStore";
import { useChatStore } from "@/store/useChatStore";

/**
 * The left rail (AGENTS.md section 20): projects, conversations, settings.
 * Add project is one click to the OS folder picker (UX change U2); the
 * settings windows are mounted by `AppShell`, not here.
 */
export function Rail() {
  const collapsed = useLayoutStore((s) => s.railCollapsed);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const setActiveProjectId = useProjectStore((s) => s.setActiveProjectId);
  const importProject = useProjectStore((s) => s.importProject);
  const projectError = useProjectStore((s) => s.error);
  const archiveManyProjects = useProjectStore((s) => s.archiveMany);

  const conversations = useChatStore((s) => s.conversations);
  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const loadConversations = useChatStore((s) => s.loadConversations);
  const selectConversation = useChatStore((s) => s.selectConversation);
  const newConversation = useChatStore((s) => s.newConversation);
  const deleteManyConversations = useChatStore((s) => s.deleteManyConversations);

  useEffect(() => {
    if (activeProjectId !== null) void loadConversations(activeProjectId);
    setConversationSelectMode(false);
    setSelectedConversationIds(new Set());
  }, [activeProjectId, loadConversations]);

  // Bulk selection is opt-in, not hover-driven: a "Select" button in each
  // section header toggles that section's `selectMode`. Only while a
  // section is in select mode do its rows show checkboxes at all — the two
  // sections' modes and selections are entirely independent.
  const [projectSelectMode, setProjectSelectMode] = useState(false);
  const [conversationSelectMode, setConversationSelectMode] = useState(false);
  const [selectedProjectIds, setSelectedProjectIds] = useState<Set<number>>(new Set());
  const [selectedConversationIds, setSelectedConversationIds] = useState<Set<number>>(
    new Set(),
  );

  function toggleProjectSelectMode() {
    setProjectSelectMode((prev) => !prev);
    setSelectedProjectIds(new Set());
  }

  function toggleConversationSelectMode() {
    setConversationSelectMode((prev) => !prev);
    setSelectedConversationIds(new Set());
  }

  function toggleProjectChecked(id: number, checked: boolean) {
    setSelectedProjectIds((prev) => {
      const next = new Set(prev);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  function toggleConversationChecked(id: number, checked: boolean) {
    setSelectedConversationIds((prev) => {
      const next = new Set(prev);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  const [confirmingBulkDeleteProjects, setConfirmingBulkDeleteProjects] = useState(false);
  const [confirmingBulkDeleteConversations, setConfirmingBulkDeleteConversations] =
    useState(false);
  const [bulkDeletingProjects, setBulkDeletingProjects] = useState(false);
  const [bulkDeletingConversations, setBulkDeletingConversations] = useState(false);

  async function handleBulkDeleteProjects() {
    setBulkDeletingProjects(true);
    await archiveManyProjects(Array.from(selectedProjectIds));
    setBulkDeletingProjects(false);
    setConfirmingBulkDeleteProjects(false);
    setSelectedProjectIds(new Set());
    setProjectSelectMode(false);
  }

  async function handleBulkDeleteConversations() {
    setBulkDeletingConversations(true);
    await deleteManyConversations(Array.from(selectedConversationIds));
    setBulkDeletingConversations(false);
    setConfirmingBulkDeleteConversations(false);
    setSelectedConversationIds(new Set());
    setConversationSelectMode(false);
  }

  return (
    <nav className="bg-background flex h-full min-w-0 flex-col overflow-hidden">
      {/*
        Projects and Chats split the rail's height evenly (`flex-1 min-h-0`
        on both) and each scrolls independently once its own list outgrows
        its half — a long project list no longer pushes Chats down and off
        the bottom of the rail the way an unbounded, non-scrolling Projects
        section used to.
      */}
      <div className={collapsed ? "flex min-h-0 flex-1 flex-col px-2 py-3" : "flex min-h-0 flex-1 flex-col p-2"}>
        <SectionLabel
          collapsed={collapsed}
          icon={SquareStack}
          label="Projects"
          selectMode={projectSelectMode}
          onToggleSelectMode={projects.length > 0 ? toggleProjectSelectMode : undefined}
        />

        {/*
          Radix's ScrollArea viewport measures its child's natural content
          width for overflow detection, so a plain `w-full` on that child
          still resolves against its own content size, not the panel's
          actual pixel width — the truncation this rail depends on silently
          stops working the moment any row's untruncated text would be
          wider than the panel. `w-0 min-w-full` is the standard escape: it
          forces the block to take exactly the viewport's available width
          regardless of content.
        */}
        <ScrollArea className="min-h-0 min-w-0 flex-1" type="always">
          <div className={collapsed ? "w-0 min-w-full space-y-1 pr-2.5 pb-1" : "w-0 min-w-full space-y-1.5 pr-2.5 pb-1"}>
            {projects.length === 0 ? (
              <EmptySection collapsed={collapsed} text="Add a project to begin" />
            ) : (
              projects.map((project) => (
                <RailProjectItem
                  key={project.id}
                  project={project}
                  active={project.id === activeProjectId}
                  collapsed={collapsed}
                  onSelect={setActiveProjectId}
                  onOpenSettings={(p) => openProjectSettings(p.id)}
                  selectionMode={!collapsed && projectSelectMode}
                  checked={selectedProjectIds.has(project.id)}
                  onToggleChecked={toggleProjectChecked}
                />
              ))
            )}
          </div>
        </ScrollArea>

        {!collapsed && projectSelectMode ? (
          selectedProjectIds.size > 0 && (
            <BulkActionBar
              count={selectedProjectIds.size}
              noun="project"
              onDelete={() => setConfirmingBulkDeleteProjects(true)}
            />
          )
        ) : (
          <div className="shrink-0 pt-1">
            <AddProjectButton collapsed={collapsed} onClick={() => void importProject()} />
          </div>
        )}

        {projectError && !collapsed && (
          <p role="alert" className="text-destructive px-2 py-1 text-[11px] break-words">
            {projectError}
          </p>
        )}
      </div>

      <Separator className="mx-2" />

      <div className={collapsed ? "flex min-h-0 flex-1 flex-col px-2 pt-3" : "flex min-h-0 flex-1 flex-col p-2"}>
        <SectionLabel
          collapsed={collapsed}
          icon={MessageSquarePlus}
          label="Chats"
          selectMode={conversationSelectMode}
          onToggleSelectMode={
            conversations.length > 0 ? toggleConversationSelectMode : undefined
          }
        />

        {!collapsed && conversationSelectMode ? (
          selectedConversationIds.size > 0 && (
            <BulkActionBar
              count={selectedConversationIds.size}
              noun="conversation"
              onDelete={() => setConfirmingBulkDeleteConversations(true)}
              className="mb-1"
            />
          )
        ) : (
          <div className="shrink-0 pb-1">
            <NewConversationButton
              collapsed={collapsed}
              disabled={activeProjectId === null}
              onClick={() => {
                if (activeProjectId !== null) void newConversation(activeProjectId);
              }}
            />
          </div>
        )}

        <ScrollArea className="min-h-0 min-w-0 flex-1" type="always">
          <div className={collapsed ? "w-0 min-w-full space-y-1 pr-2.5 pb-2" : "w-0 min-w-full space-y-1.5 pr-2.5 pb-2"}>
            {activeProjectId === null ? (
              <EmptySection collapsed={collapsed} text="Select a project first" />
            ) : conversations.length === 0 ? (
              <EmptySection collapsed={collapsed} text="No conversations yet" />
            ) : (
              conversations.map((conversation) => (
                <RailConversationItem
                  key={conversation.id}
                  conversation={conversation}
                  active={conversation.id === activeConversationId}
                  collapsed={collapsed}
                  onSelect={(id) => void selectConversation(id)}
                  selectionMode={!collapsed && conversationSelectMode}
                  checked={selectedConversationIds.has(conversation.id)}
                  onToggleChecked={toggleConversationChecked}
                />
              ))
            )}
          </div>
        </ScrollArea>
      </div>

      <div className="border-border border-t p-2">
        {collapsed ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                variant="ghost"
                size="icon"
                className="size-8"
                aria-label="Settings"
                onClick={() => openAppSettings()}
              >
                <Settings className="size-4" strokeWidth={1.5} />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="right">Settings</TooltipContent>
          </Tooltip>
        ) : (
          <Button
            variant="ghost"
            className="text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
            onClick={() => openAppSettings()}
          >
            <Settings className="size-4" strokeWidth={1.5} />
            Settings
          </Button>
        )}
      </div>

      <ConfirmDeleteDialog
        open={confirmingBulkDeleteProjects}
        title={`Delete ${selectedProjectIds.size} project${selectedProjectIds.size === 1 ? "" : "s"}?`}
        description="They will be removed from the rail. This won't delete anything on disk."
        busy={bulkDeletingProjects}
        onCancel={() => setConfirmingBulkDeleteProjects(false)}
        onConfirm={() => void handleBulkDeleteProjects()}
      />
      <ConfirmDeleteDialog
        open={confirmingBulkDeleteConversations}
        title={`Delete ${selectedConversationIds.size} conversation${selectedConversationIds.size === 1 ? "" : "s"}?`}
        description="They will be removed from the rail."
        busy={bulkDeletingConversations}
        onCancel={() => setConfirmingBulkDeleteConversations(false)}
        onConfirm={() => void handleBulkDeleteConversations()}
      />
    </nav>
  );
}

function AddProjectButton({ collapsed, onClick }: { collapsed: boolean; onClick: () => void }) {
  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label="Add project"
            onClick={onClick}
            className="text-muted-foreground size-8"
          >
            <FolderPlus className="size-4" strokeWidth={1.5} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="right">Add project — choose a folder</TooltipContent>
      </Tooltip>
    );
  }
  return (
    <Button
      variant="ghost"
      size="sm"
      onClick={onClick}
      className="text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
      title="Choose a folder"
    >
      <FolderPlus className="size-4" strokeWidth={1.5} />
      Add project
    </Button>
  );
}

/**
 * Appears below the row list once at least one row is checked, while the
 * section is in select mode — replaces "Add project" / "New conversation"
 * for that window so selecting a row can't visually collide with the
 * section's primary action. Exiting select mode (with or without a
 * selection) happens from the header's Select/Done toggle, not from here.
 */
function BulkActionBar({
  count,
  noun,
  onDelete,
  className,
}: {
  count: number;
  noun: string;
  onDelete: () => void;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "border-border bg-muted/40 flex h-8 shrink-0 items-center justify-between rounded-md border px-2",
        className,
      )}
    >
      <span className="text-ui font-medium">
        {count} {noun}
        {count === 1 ? "" : "s"} selected
      </span>
      <Button
        variant="ghost"
        size="sm"
        onClick={onDelete}
        className="text-destructive hover:text-destructive h-6 gap-1 px-1.5 text-[11px] font-normal"
      >
        <Trash2 className="size-3.5" strokeWidth={1.5} />
        Delete
      </Button>
    </div>
  );
}

/**
 * The section header. In expanded mode it also carries the bulk-selection
 * entry point: a small "Select" button that toggles that section into
 * selection mode (rows grow checkboxes) and back to "Done" while active —
 * the only way in or out of selection mode, so it never conflicts with a
 * row's own click-to-open or hover state.
 */
function SectionLabel({
  collapsed,
  icon: Icon,
  label,
  selectMode = false,
  onToggleSelectMode,
}: {
  collapsed: boolean;
  icon: typeof Settings;
  label: string;
  selectMode?: boolean;
  onToggleSelectMode?: () => void;
}) {
  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <div className="text-muted-foreground grid h-8 w-8 place-items-center">
            <Icon className="size-4" strokeWidth={1.5} />
          </div>
        </TooltipTrigger>
        <TooltipContent side="right">{label}</TooltipContent>
      </Tooltip>
    );
  }
  return (
    <div className="flex items-center justify-between px-2 pt-1 pb-1">
      <p className="text-muted-foreground text-[11px] tracking-wide uppercase">{label}</p>
      {onToggleSelectMode && (
        <button
          type="button"
          onClick={onToggleSelectMode}
          className={cn(
            "flex cursor-pointer items-center gap-1 rounded-sm px-1 py-0.5 text-[11px] font-medium transition-colors",
            selectMode
              ? "text-foreground"
              : "text-muted-foreground hover:text-foreground",
          )}
        >
          {selectMode ? (
            "Done"
          ) : (
            <>
              <ListChecks className="size-3" strokeWidth={1.5} />
              Select
            </>
          )}
        </button>
      )}
    </div>
  );
}

function EmptySection({ collapsed, text }: { collapsed: boolean; text: string }) {
  if (collapsed) return null;
  return <p className="text-muted-foreground px-2 py-1.5 text-ui">{text}</p>;
}

function NewConversationButton({
  collapsed,
  disabled,
  onClick,
}: {
  collapsed: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  const label = "New conversation";

  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <span className="block">
            <Button
              variant="ghost"
              size="icon"
              disabled={disabled}
              aria-label={label}
              onClick={onClick}
              className="text-muted-foreground size-8"
            >
              <MessageSquarePlus className="size-4" strokeWidth={1.5} />
            </Button>
          </span>
        </TooltipTrigger>
        <TooltipContent side="right">{label}</TooltipContent>
      </Tooltip>
    );
  }

  return (
    <Button
      variant="ghost"
      size="sm"
      disabled={disabled}
      onClick={onClick}
      className="text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
    >
      <MessageSquarePlus className="size-4" strokeWidth={1.5} />
      {label}
    </Button>
  );
}

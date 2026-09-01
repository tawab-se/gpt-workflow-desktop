import { useEffect, useMemo, useState } from "react";
import {
  Archive,
  Check,
  ChevronsUpDown,
  FolderPlus,
  Plus,
  Settings2,
  ArchiveRestore,
  Search,
  Trash2,
} from "lucide-react";

import { ConfirmDeleteDialog } from "@/components/layout/ConfirmDeleteDialog";
import { RailConversationItem } from "@/components/layout/RailConversationItem";
import { UtilityRail } from "@/components/layout/UtilityRail";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useChatStore } from "@/store/useChatStore";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useActiveProject, useProjectStore } from "@/store/useProjectStore";

/** OpenCovibe-inspired two-level workspace rail: app destinations plus project chats. */
export function Rail() {
  const collapsed = useLayoutStore((s) => s.railCollapsed);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const projects = useProjectStore((s) => s.projects);
  const project = useActiveProject();
  const setActiveProjectId = useProjectStore((s) => s.setActiveProjectId);
  const importProject = useProjectStore((s) => s.importProject);
  const projectError = useProjectStore((s) => s.error);
  const importStatus = useProjectStore((s) => s.importStatus);
  const importing = useProjectStore((s) => s.importing);

  const conversations = useChatStore((s) => s.conversations);
  const archivedConversations = useChatStore((s) => s.archivedConversations);
  const lastArchivedConversation = useChatStore((s) => s.lastArchivedConversation);
  const conversationError = useChatStore((s) => s.conversationError);
  const activeStreams = useChatStore((s) => s.activeStreams);
  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const loadingConversations = useChatStore((s) => s.loadingConversations);
  const loadConversations = useChatStore((s) => s.loadConversations);
  const selectConversation = useChatStore((s) => s.selectConversation);
  const newConversation = useChatStore((s) => s.newConversation);
  const archiveManyConversations = useChatStore((s) => s.archiveManyConversations);
  const deleteManyConversations = useChatStore((s) => s.deleteManyConversations);
  const restoreConversation = useChatStore((s) => s.restoreConversation);

  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<number>>(new Set());
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [archiving, setArchiving] = useState(false);
  const [showArchived, setShowArchived] = useState(false);
  const [query, setQuery] = useState("");

  const filteredConversations = useMemo(() => {
    const normalized = query.trim().toLocaleLowerCase();
    if (!normalized) return conversations;
    return conversations.filter((conversation) =>
      conversation.title.toLocaleLowerCase().includes(normalized),
    );
  }, [conversations, query]);

  useEffect(() => {
    if (project) void loadConversations(project.id);
    else useChatStore.getState().clear();
    setSelectMode(false);
    setSelectedIds(new Set());
    setQuery("");
  }, [project, loadConversations]);

  function toggleChecked(id: number, checked: boolean) {
    setSelectedIds((current) => {
      const next = new Set(current);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  // A chat with a turn still running is left out of both bulk actions, for
  // the same reason its own menu disables them: removing it out from under a
  // run that is still streaming or working through its tools loses work in
  // progress. Only the running ones are skipped — one busy chat should not
  // block the other nine from being cleared — and any that were skipped stay
  // selected, so what did not happen is still on screen.
  const actionableIds = Array.from(selectedIds).filter((id) => !activeStreams[id]);
  const actionableCount = actionableIds.length;
  const runningSelectedCount = selectedIds.size - actionableCount;
  const keepRunningSelected = () =>
    new Set(Array.from(selectedIds).filter((id) => activeStreams[id]));

  async function deleteSelected() {
    setDeleting(true);
    if (actionableIds.length > 0) await deleteManyConversations(actionableIds);
    setDeleting(false);
    setConfirmingDelete(false);
    setSelectedIds(keepRunningSelected());
    setSelectMode(false);
  }

  async function archiveSelected() {
    setArchiving(true);
    if (actionableIds.length > 0) await archiveManyConversations(actionableIds);
    setArchiving(false);
    setSelectedIds(keepRunningSelected());
    setSelectMode(false);
  }

  if (collapsed) {
    return <UtilityRail />;
  }

  return (
    <div className="bg-sidebar flex h-full min-w-0 overflow-hidden">
      <UtilityRail />
      <nav className="flex min-w-0 flex-1 flex-col overflow-hidden px-2 py-2" aria-label="Conversations">
        <Button
          variant="ghost"
          className="text-muted-foreground hover:text-foreground h-8 w-full justify-start px-2 text-ui font-normal"
          disabled={importing}
          onClick={() => void importProject()}
        >
          <FolderPlus className="size-3.5" strokeWidth={1.5} /> {importing ? "Opening…" : "Add project"}
        </Button>

        <ProjectSwitcher
          projects={projects}
          streamingProjectIds={new Set(Object.values(activeStreams).map((stream) => stream.projectId))}
          activeId={project?.id ?? null}
          activeName={project?.name ?? "Select a project"}
          onSelect={setActiveProjectId}
          onAdd={() => void importProject()}
          onSettings={() => project && openProjectSettings(project.id)}
        />

        <div className="mt-3 mb-1 flex h-7 items-center px-2">
          <span className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">Chats</span>
          <Tooltip>
            <TooltipTrigger asChild>
              <button
                type="button"
                aria-label="New chat"
                disabled={!project}
                onClick={() => project && void newConversation(project.id)}
                className="text-muted-foreground hover:text-foreground hover:bg-hover-surface ml-2 grid size-5 cursor-pointer place-items-center rounded-sm transition-colors disabled:pointer-events-none disabled:opacity-40"
              >
                <Plus className="size-3.5" strokeWidth={1.5} />
              </button>
            </TooltipTrigger>
            <TooltipContent side="right">New chat</TooltipContent>
          </Tooltip>
          {conversations.length > 0 && (
            <button
              type="button"
              onClick={() => {
                setSelectMode((value) => !value);
                setSelectedIds(new Set());
              }}
              className="text-muted-foreground hover:text-foreground ml-auto cursor-pointer text-[11px]"
            >
              {selectMode ? "Done" : "Select"}
            </button>
          )}
        </div>

        {conversations.length > 4 && (
          <div className="relative mb-2">
            <Search className="text-muted-foreground pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2" strokeWidth={1.5} />
            <Input
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search chats"
              aria-label="Search conversations"
              className="bg-background/50 h-8 pl-8 text-xs"
            />
          </div>
        )}

        {selectMode && selectedIds.size > 0 && (
          <div className="mb-1 space-y-1">
            <div className="flex items-center gap-1">
              <button
                type="button"
                disabled={archiving || actionableCount === 0}
                onClick={() => void archiveSelected()}
                className="text-muted-foreground hover:text-foreground hover:bg-hover-surface flex h-8 flex-1 cursor-pointer items-center gap-2 rounded-md px-2 text-ui disabled:pointer-events-none disabled:opacity-40"
              >
                <Archive className="size-3.5" strokeWidth={1.5} /> Archive {actionableCount}
              </button>
              <button
                type="button"
                disabled={actionableCount === 0}
                onClick={() => setConfirmingDelete(true)}
                className="text-destructive hover:bg-destructive/10 flex h-8 flex-1 cursor-pointer items-center gap-2 rounded-md px-2 text-ui disabled:pointer-events-none disabled:opacity-40"
              >
                <Trash2 className="size-3.5" strokeWidth={1.5} /> Delete {actionableCount}
              </button>
            </div>
            {/* The counts above exclude running chats, so say why they differ
                from what is ticked rather than letting a selection silently
                do less than it says. */}
            {runningSelectedCount > 0 && (
              <p className="text-muted-foreground px-2 text-[11px]">
                {runningSelectedCount === 1
                  ? "1 selected chat is still working and will be left alone."
                  : `${runningSelectedCount} selected chats are still working and will be left alone.`}
              </p>
            )}
          </div>
        )}

        <ScrollArea className="min-h-0 min-w-0 flex-1">
          <div className="w-0 min-w-full space-y-1 pr-2 pb-2">
          {!project ? (
            <RailEmpty>Choose a project to see its chats.</RailEmpty>
          ) : loadingConversations && conversations.length === 0 ? (
            <RailEmpty>Loading chats…</RailEmpty>
          ) : conversations.length === 0 ? (
            <RailEmpty>No chats yet.</RailEmpty>
          ) : filteredConversations.length === 0 ? (
            <RailEmpty>No chats match your search.</RailEmpty>
          ) : (
            filteredConversations.map((conversation) => (
              <RailConversationItem
                key={conversation.id}
                conversation={conversation}
                active={conversation.id === activeConversationId}
                collapsed={false}
                onSelect={(id) => void selectConversation(id)}
                selectionMode={selectMode}
                checked={selectedIds.has(conversation.id)}
                onToggleChecked={toggleChecked}
                streaming={Boolean(activeStreams[conversation.id])}
              />
            ))
          )}
          </div>
        </ScrollArea>

        {project && archivedConversations.length > 0 && (
          <div className="border-border border-t pt-1">
            <button
              type="button"
              onClick={() => setShowArchived((value) => !value)}
              className="text-muted-foreground hover:text-foreground flex h-8 w-full cursor-pointer items-center gap-2 px-2 text-ui"
              aria-expanded={showArchived}
            >
              <ArchiveRestore className="size-3.5" strokeWidth={1.5} /> Archived ({archivedConversations.length})
            </button>
            {showArchived && (
              <ul className="max-h-32 overflow-auto pb-1">
                {archivedConversations.map((conversation) => (
                  <li key={conversation.id} className="flex items-center gap-2 px-2 py-1 text-ui">
                    <span className="min-w-0 flex-1 truncate">{conversation.title}</span>
                    <Button
                      size="sm"
                      variant="ghost"
                      className="h-6 px-1.5"
                      onClick={() => void restoreConversation(conversation.id)}
                    >
                      Restore
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}

        {lastArchivedConversation && (
          <div role="status" className="border-border flex items-center gap-2 border-t px-2 py-1.5 text-ui">
            <span className="min-w-0 flex-1 truncate">Archived {lastArchivedConversation.title}</span>
            <Button
              size="sm"
              variant="ghost"
              className="h-6 px-1.5"
              onClick={() => void restoreConversation(lastArchivedConversation.id)}
            >
              Undo
            </Button>
          </div>
        )}

      {conversationError && (
        <div role="alert" className="text-destructive px-2 py-1 text-ui">
          <p>{conversationError}</p>
          {project && <button className="mt-1 underline" onClick={() => void loadConversations(project.id)}>Try again</button>}
        </div>
      )}

      {projectError && (
        <p role="alert" className="text-destructive px-2 py-1 text-[11px] break-words">
          {projectError}
        </p>
      )}
      {importStatus && !projectError && (
        <div role="status" className="text-success flex items-center gap-2 px-2 py-1 text-ui">
          <span className="min-w-0 flex-1 break-words">{importStatus}</span>
        </div>
      )}

        <ConfirmDeleteDialog
          open={confirmingDelete}
          title={`Delete ${actionableCount} conversation${actionableCount === 1 ? "" : "s"}?`}
          description="This cannot be undone — every message in the selected chats is permanently deleted."
          busy={deleting}
          onCancel={() => setConfirmingDelete(false)}
          onConfirm={() => void deleteSelected()}
        />
      </nav>
    </div>
  );
}

function ProjectSwitcher({
  projects,
  streamingProjectIds,
  activeId,
  activeName,
  onSelect,
  onAdd,
  onSettings,
}: {
  projects: ReturnType<typeof useProjectStore.getState>["projects"];
  streamingProjectIds: Set<number>;
  activeId: number | null;
  activeName: string;
  onSelect: (id: number) => void;
  onAdd: () => void;
  onSettings: () => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger className="hover:bg-hover-surface flex h-10 w-full min-w-0 items-center gap-2 rounded-md px-2 text-left outline-none">
        <span className="bg-primary/15 text-primary grid size-6 shrink-0 place-items-center rounded-md text-[11px] font-semibold">
          {activeName.trim().charAt(0).toUpperCase() || "D"}
        </span>
        <span className="min-w-0 flex-1 truncate text-ui font-medium">{activeName}</span>
        <ChevronsUpDown className="text-muted-foreground size-3.5 shrink-0" strokeWidth={1.5} />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-64">
        <DropdownMenuLabel>Projects</DropdownMenuLabel>
        {projects.map((item) => (
          <DropdownMenuItem key={item.id} onSelect={() => onSelect(item.id)}>
            <span className="bg-muted grid size-5 place-items-center rounded-sm text-[10px] font-medium">
              {item.name.trim().charAt(0).toUpperCase() || "?"}
            </span>
            <span className="min-w-0 flex-1 truncate">{item.name}</span>
            {streamingProjectIds.has(item.id) && <span className="bg-primary size-1.5 animate-pulse rounded-full" aria-label="Response in progress" />}
            {item.id === activeId && <Check className="text-primary" strokeWidth={1.5} />}
          </DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={onAdd}>
          <FolderPlus strokeWidth={1.5} />
          Add project
        </DropdownMenuItem>
        <DropdownMenuItem disabled={activeId === null} onSelect={onSettings}>
          <Settings2 strokeWidth={1.5} />
          Project settings
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function RailEmpty({ children }: { children: string }) {
  return <p className="text-muted-foreground px-2 py-3 text-ui">{children}</p>;
}

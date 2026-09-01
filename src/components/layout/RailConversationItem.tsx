import { useEffect, useRef, useState } from "react";
import { Archive, Loader2, MessageSquare, MoreHorizontal, Pencil, Trash2 } from "lucide-react";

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
import type { Conversation } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useChatStore } from "@/store/useChatStore";

interface RailConversationItemProps {
  conversation: Conversation;
  active: boolean;
  collapsed: boolean;
  onSelect: (id: number) => void;
  selectionMode: boolean;
  checked: boolean;
  onToggleChecked: (id: number, checked: boolean) => void;
  streaming?: boolean;
}

export function RailConversationItem({
  conversation,
  active,
  collapsed,
  onSelect,
  selectionMode,
  checked,
  onToggleChecked,
  streaming = false,
}: RailConversationItemProps) {
  const renameConversation = useChatStore((s) => s.renameConversation);
  const archiveConversation = useChatStore((s) => s.archiveConversation);
  const deleteConversation = useChatStore((s) => s.deleteConversation);

  const [renaming, setRenaming] = useState(false);
  const [draftTitle, setDraftTitle] = useState(conversation.title);
  const inputRef = useRef<HTMLInputElement>(null);
  const { ref: titleRef, isTruncated: titleTruncated } = useIsTruncated<HTMLSpanElement>();
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [archiving, setArchiving] = useState(false);

  useEffect(() => {
    if (renaming) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [renaming]);

  function startRename() {
    setDraftTitle(conversation.title);
    setRenaming(true);
  }

  async function commitRename() {
    setRenaming(false);
    const trimmed = draftTitle.trim();
    if (!trimmed || trimmed === conversation.title) return;
    await renameConversation(conversation.id, trimmed);
  }

  async function handleDelete() {
    setDeleting(true);
    await deleteConversation(conversation.id);
    setDeleting(false);
    setConfirmingDelete(false);
  }

  async function handleArchive() {
    setArchiving(true);
    await archiveConversation(conversation.id);
    setArchiving(false);
  }

  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger
          onClick={() => onSelect(conversation.id)}
          className={cn(
            "relative grid h-8 w-8 place-items-center rounded-md transition-colors duration-100",
            active
              ? "bg-muted text-foreground"
              : "text-muted-foreground hover:bg-muted hover:text-foreground",
          )}
        >
          {active && (
            <span className="bg-primary absolute top-1 bottom-1 -left-2 w-0.5 rounded-full" />
          )}
          <MessageSquare className="size-4" strokeWidth={1.5} />
          {streaming && <span className="bg-primary absolute right-0.5 bottom-0.5 size-1.5 animate-pulse rounded-full" />}
        </TooltipTrigger>
        <TooltipContent side="right">{conversation.title}</TooltipContent>
      </Tooltip>
    );
  }

  if (renaming) {
    return (
      <div className="relative flex h-8 items-center rounded-md px-2">
        <input
          ref={inputRef}
          value={draftTitle}
          onChange={(e) => setDraftTitle(e.target.value)}
          onBlur={() => void commitRename()}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void commitRename();
            } else if (e.key === "Escape") {
              e.preventDefault();
              setRenaming(false);
            }
          }}
          className="border-border bg-background text-foreground w-full min-w-0 rounded-sm border px-1.5 py-0.5 text-ui outline-none"
        />
      </div>
    );
  }

  return (
    <div
      className={cn(
        "group relative flex h-13 w-full min-w-0 items-center rounded-md pr-1.5 pl-2.5 transition-colors duration-100",
        active
          ? "bg-selected-surface text-foreground"
          : "text-muted-foreground hover:bg-hover-surface hover:text-foreground",
      )}
    >
      {active && (
        <span className="bg-primary absolute top-1.5 bottom-1.5 left-0 w-0.5 rounded-full" />
      )}
      {selectionMode && (
        <div className="mr-1.5 shrink-0">
          <RailRowCheckbox
            checked={checked}
            onChange={(next) => onToggleChecked(conversation.id, next)}
            label={`Select ${conversation.title}`}
          />
        </div>
      )}
      <button
        type="button"
        onClick={() => onSelect(conversation.id)}
        onDoubleClick={startRename}
        className="flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 text-left"
      >
        {titleTruncated ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span ref={titleRef} className="block truncate text-ui font-medium">
                {conversation.title}
              </span>
            </TooltipTrigger>
            <TooltipContent side="top">{conversation.title}</TooltipContent>
          </Tooltip>
        ) : (
          <span ref={titleRef} className="block truncate text-ui font-medium">
            {conversation.title}
          </span>
        )}
        <span className="text-muted-foreground font-mono text-[10px]">
          {formatConversationTime(conversation.createdAt)}
        </span>
      </button>

      {streaming && <Loader2 className="text-primary mr-1 size-3 animate-spin" aria-label="Response in progress" />}

      {!selectionMode && (
      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label={`${conversation.title} actions`}
          className="text-muted-foreground hover:text-foreground focus-visible:ring-ring grid size-6 shrink-0 cursor-pointer place-items-center rounded-sm opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 data-[state=open]:opacity-100"
        >
          <MoreHorizontal className="size-4" strokeWidth={1.5} />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          {/*
            Renaming is safe mid-run: it touches the title, not the messages
            the run is still writing. Archiving and deleting are not — they
            take the conversation out from under a turn that is still
            streaming or working through its tools, so they stay disabled
            until it finishes, with the reason named rather than left to be
            guessed from a greyed-out row.
          */}
          <DropdownMenuItem onSelect={startRename}>
            <Pencil strokeWidth={1.5} />
            Rename
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={archiving || streaming}
            onSelect={() => void handleArchive()}
          >
            <Archive strokeWidth={1.5} />
            Archive
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            disabled={streaming}
            className="text-destructive focus:text-destructive"
            onSelect={() => setConfirmingDelete(true)}
          >
            <Trash2 strokeWidth={1.5} />
            Delete
          </DropdownMenuItem>
          {streaming && (
            <p className="text-muted-foreground px-2 py-1.5 text-[11px]">
              This chat is working — stop it to archive or delete.
            </p>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
      )}

      <ConfirmDeleteDialog
        open={confirmingDelete}
        title={`Delete “${conversation.title}”?`}
        description="This cannot be undone — every message in this chat is permanently deleted."
        busy={deleting}
        onCancel={() => setConfirmingDelete(false)}
        onConfirm={() => void handleDelete()}
      />
    </div>
  );
}

function formatConversationTime(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  const elapsed = Date.now() - date.getTime();
  const minutes = Math.max(0, Math.floor(elapsed / 60_000));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days}d ago`;
  return date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

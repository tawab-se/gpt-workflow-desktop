import { useEffect, useRef, useState } from "react";
import { MessageSquare, MoreHorizontal, Pencil, Trash2 } from "lucide-react";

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
}

export function RailConversationItem({
  conversation,
  active,
  collapsed,
  onSelect,
  selectionMode,
  checked,
  onToggleChecked,
}: RailConversationItemProps) {
  const renameConversation = useChatStore((s) => s.renameConversation);
  const deleteConversation = useChatStore((s) => s.deleteConversation);

  const [renaming, setRenaming] = useState(false);
  const [draftTitle, setDraftTitle] = useState(conversation.title);
  const inputRef = useRef<HTMLInputElement>(null);
  const { ref: titleRef, isTruncated: titleTruncated } = useIsTruncated<HTMLSpanElement>();
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);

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
        "group relative flex h-8 w-full min-w-0 items-center rounded-md border pr-1 pl-2 transition-colors duration-100",
        active
          ? "bg-primary/10 border-primary/30 text-foreground"
          : "border-border/60 text-muted-foreground hover:bg-muted hover:border-border hover:text-foreground",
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
        className="min-w-0 flex-1 cursor-pointer text-left"
      >
        {titleTruncated ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span ref={titleRef} className="block truncate text-ui">
                {conversation.title}
              </span>
            </TooltipTrigger>
            <TooltipContent side="top">{conversation.title}</TooltipContent>
          </Tooltip>
        ) : (
          <span ref={titleRef} className="block truncate text-ui">
            {conversation.title}
          </span>
        )}
      </button>

      {!selectionMode && (
      <DropdownMenu>
        <DropdownMenuTrigger
          aria-label={`${conversation.title} actions`}
          className="text-muted-foreground hover:text-foreground grid size-6 shrink-0 cursor-pointer place-items-center rounded-sm opacity-0 transition-opacity group-hover:opacity-100 data-[state=open]:opacity-100"
        >
          <MoreHorizontal className="size-4" strokeWidth={1.5} />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuItem onSelect={startRename}>
            <Pencil strokeWidth={1.5} />
            Rename
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem
            className="text-destructive focus:text-destructive"
            onSelect={() => setConfirmingDelete(true)}
          >
            <Trash2 strokeWidth={1.5} />
            Delete
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      )}

      <ConfirmDeleteDialog
        open={confirmingDelete}
        title="Delete this conversation?"
        description="It will be removed from the rail."
        busy={deleting}
        onCancel={() => setConfirmingDelete(false)}
        onConfirm={() => void handleDelete()}
      />
    </div>
  );
}

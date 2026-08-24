import { MessageSquare } from "lucide-react";

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

/**
 * One conversation row.
 *
 * Phase 2 owns conversations, so nothing renders this yet — the rail shows
 * "No conversations yet". It exists now because the row is part of the shell's
 * shape, and defining it here keeps Phase 2 to wiring rather than design.
 */
export interface RailConversation {
  id: number;
  title: string;
}

interface RailConversationItemProps {
  conversation: RailConversation;
  active: boolean;
  collapsed: boolean;
  onSelect: (id: number) => void;
}

export function RailConversationItem({
  conversation,
  active,
  collapsed,
  onSelect,
}: RailConversationItemProps) {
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

  return (
    <button
      type="button"
      onClick={() => onSelect(conversation.id)}
      className={cn(
        "relative flex h-8 w-full items-center rounded-md px-2 text-left text-ui transition-colors duration-100",
        active
          ? "bg-muted text-foreground"
          : "text-muted-foreground hover:bg-muted hover:text-foreground",
      )}
    >
      {active && (
        <span className="bg-primary absolute top-1 bottom-1 -left-1 w-0.5 rounded-full" />
      )}
      <span className="truncate">{conversation.title}</span>
    </button>
  );
}

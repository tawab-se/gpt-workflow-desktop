import { useState } from "react";
import { ChevronRight, Terminal } from "lucide-react";

import { cn } from "@/lib/utils";

/**
 * A `tool_result` row: collapsed by default. Nothing in Phase 2 produces one
 * of these yet (repair feedback is Phase 5), but `MESSAGE_ROLES` already
 * includes it and the transcript has to render every role it can be handed.
 */
interface ToolResultMessageProps {
  content: string;
}

export function ToolResultMessage({ content }: ToolResultMessageProps) {
  const [open, setOpen] = useState(false);

  return (
    <div className="border-border bg-card rounded-md border">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        className="text-muted-foreground hover:text-foreground flex w-full items-center gap-2 px-3 py-2 text-left text-ui"
        aria-expanded={open}
      >
        <ChevronRight
          className={cn("size-3.5 shrink-0 transition-transform", open && "rotate-90")}
          strokeWidth={1.5}
        />
        <Terminal className="size-3.5 shrink-0" strokeWidth={1.5} />
        <span className="truncate">Tool result</span>
      </button>
      {open && (
        <pre className="border-border text-muted-foreground overflow-x-auto border-t px-3 py-2 font-mono text-[11px] whitespace-pre-wrap">
          {content}
        </pre>
      )}
    </div>
  );
}

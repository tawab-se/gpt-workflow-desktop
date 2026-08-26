import { useEffect, useMemo, useState } from "react";
import { BookOpen, ChevronRight, Globe2, Loader2, Search, Sparkles } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { AgentToolCall, ChatMessage } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAgentActivityStore } from "@/store/useAgentActivityStore";
import { useChatStore } from "@/store/useChatStore";

const LABEL: Record<AgentToolCall["toolName"], string> = {
  search_project: "Search project",
  read_project_files: "Read project files",
  web_search: "Search web",
};

const ICON = {
  search_project: Search,
  read_project_files: BookOpen,
  web_search: Globe2,
} satisfies Record<AgentToolCall["toolName"], typeof Search>;

interface ActivityTurn {
  assistant: ChatMessage;
  request: ChatMessage | undefined;
  calls: AgentToolCall[];
  error: string | undefined;
  loaded: boolean;
}

/** Conversation-wide, read-only view over the same activity cache used by inline messages. */
export function ActivityPanel() {
  const messages = useChatStore((state) => state.messages);
  const callsByMessage = useAgentActivityStore((state) => state.callsByMessage);
  const loadedByMessage = useAgentActivityStore((state) => state.loaded);
  const errorsByMessage = useAgentActivityStore((state) => state.errors);
  const ensureLoaded = useAgentActivityStore((state) => state.ensureLoaded);
  const refresh = useAgentActivityStore((state) => state.refresh);

  const assistants = useMemo(
    () => messages.filter((message) => message.role === "assistant"),
    [messages],
  );

  useEffect(() => {
    for (const message of assistants) void ensureLoaded(message.id);
  }, [assistants, ensureLoaded]);

  const turns = useMemo<ActivityTurn[]>(() => {
    return assistants.map((assistant) => {
      const assistantIndex = messages.findIndex((message) => message.id === assistant.id);
      let request: ChatMessage | undefined;
      for (let index = assistantIndex - 1; index >= 0; index -= 1) {
        if (messages[index].role === "user") {
          request = messages[index];
          break;
        }
      }
      return {
        assistant,
        request,
        calls: callsByMessage[assistant.id] ?? [],
        error: errorsByMessage[assistant.id],
        loaded: Boolean(loadedByMessage[assistant.id]),
      };
    });
  }, [assistants, messages, callsByMessage, errorsByMessage, loadedByMessage]);

  const visibleTurns = [...turns]
    .filter((turn) => turn.calls.length > 0 || turn.error)
    .reverse();
  const loading = assistants.some((message) => !loadedByMessage[message.id]);

  if (messages.length === 0 || (visibleTurns.length === 0 && !loading)) {
    return (
      <EmptyState
        icon={Sparkles}
        title="No agent activity yet"
        description="Project searches, file reads, and web searches appear here while DevLoop works on a request."
      />
    );
  }

  if (visibleTurns.length === 0 && loading) {
    return <EmptyState icon={Loader2} title="Loading activity…" />;
  }

  return (
    <ScrollArea className="h-full">
      <div className="space-y-2 p-3">
        {visibleTurns.map((turn, index) => (
          <TurnActivity
            key={turn.assistant.id}
            turn={turn}
            ordinal={index + 1}
            onRetry={() => void refresh(turn.assistant.id)}
          />
        ))}
      </div>
    </ScrollArea>
  );
}

function TurnActivity({ turn, ordinal, onRetry }: { turn: ActivityTurn; ordinal: number; onRetry: () => void }) {
  const [open, setOpen] = useState(ordinal === 1);
  const running = turn.calls.some((call) => call.status === "requested" || call.status === "running");
  const failed = turn.calls.filter((call) => call.status === "failed" || call.status === "blocked").length;
  const title = turn.request?.content.trim() || `Turn ${ordinal}`;

  return (
    <section className="border-border bg-tool-surface overflow-hidden rounded-lg border">
      <button
        type="button"
        className="hover:bg-hover-surface flex w-full items-center gap-2 px-3 py-2 text-left"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
      >
        <ChevronRight className={cn("text-muted-foreground size-3.5 transition-transform", open && "rotate-90")} strokeWidth={1.5} />
        {running ? <Loader2 className="text-primary size-3.5 animate-spin" /> : <span className={cn("size-1.5 rounded-full", failed ? "bg-destructive" : "bg-success")} />}
        <span className="min-w-0 flex-1 truncate text-ui font-medium" title={title}>{title}</span>
        <span className="text-muted-foreground shrink-0 font-mono text-[10px]">{turn.calls.length}</span>
      </button>

      {open && (
        <div className="border-border border-t px-3 py-2">
          {turn.error && (
            <div className="mb-2 flex items-start gap-2">
              <p className="text-destructive min-w-0 flex-1 text-xs">{turn.error}</p>
              <Button size="sm" variant="ghost" className="h-6 shrink-0 px-1.5" onClick={onRetry}>Retry</Button>
            </div>
          )}
          <ol className="border-activity-line ml-1.5 space-y-2 border-l pl-4">
            {turn.calls.map((call) => {
              const ToolIcon = ICON[call.toolName];
              const callFailed = call.status === "failed" || call.status === "blocked" || call.status === "cancelled";
              return (
                <li key={call.id} className="relative min-w-0 text-xs">
                  <span className="bg-tool-surface border-activity-line absolute top-0 -left-[1.28rem] grid size-4 place-items-center rounded-full border">
                    <ToolIcon className="text-muted-foreground size-2.5" strokeWidth={1.5} />
                  </span>
                  <div className="flex min-w-0 items-center gap-1.5">
                    <span className={cn("min-w-0 flex-1 truncate", callFailed ? "text-destructive" : "text-foreground")}>{LABEL[call.toolName]}</span>
                    <span className="text-muted-foreground shrink-0">{call.status}</span>
                    {call.durationMs !== null && <span className="text-muted-foreground shrink-0 font-mono">{call.durationMs}ms</span>}
                  </div>
                  {callFailed && call.errorMessage && <p className="text-destructive mt-0.5 break-words">{call.errorMessage}</p>}
                </li>
              );
            })}
          </ol>
        </div>
      )}
    </section>
  );
}

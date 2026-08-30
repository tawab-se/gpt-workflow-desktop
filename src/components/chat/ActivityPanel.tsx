import { useEffect, useMemo, useState } from "react";
import { BookOpen, Braces, ChevronRight, CircleAlert, FileCheck2, FolderSearch, Gauge, GitBranch, Globe2, ListChecks, Loader2, MessageCircleQuestion, PencilLine, ScanSearch, Search, Sparkles } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { AgentToolCall, ChatMessage } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAgentActivityStore } from "@/store/useAgentActivityStore";
import { useChatStore } from "@/store/useChatStore";

const LABEL: Record<string, string> = {
  list_project_files: "List project files",
  search_project: "Search project",
  inspect_symbols: "Inspect symbols",
  read_project_files: "Read project files",
  get_git_context: "Check Git changes",
  get_run_diagnostics: "Read run diagnostics",
  inspect_project_paths: "Check project paths",
  search_project_text: "Search exact text",
  apply_patch_to_proposal: "Update proposal draft",
  inspect_proposal: "Review proposal draft",
  update_plan: "Update plan",
  request_user_input: "Request user input",
  get_context_remaining: "Check remaining capacity",
  web_search: "Search web",
};

const ICON: Record<string, typeof Search> = {
  list_project_files: FolderSearch,
  search_project: Search,
  inspect_symbols: Braces,
  read_project_files: BookOpen,
  get_git_context: GitBranch,
  get_run_diagnostics: CircleAlert,
  inspect_project_paths: FileCheck2,
  search_project_text: ScanSearch,
  apply_patch_to_proposal: PencilLine,
  inspect_proposal: FileCheck2,
  update_plan: ListChecks,
  request_user_input: MessageCircleQuestion,
  get_context_remaining: Gauge,
  web_search: Globe2,
};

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
        description="Project searches, file reads, and web searches appear here while DevAssist works on a request."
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
              const ToolIcon = ICON[call.toolName] ?? Sparkles;
              const callFailed = call.status === "failed" || call.status === "blocked" || call.status === "cancelled";
              const detail = activityDetail(call);
              return (
                <li key={call.id} className="relative min-w-0 text-xs">
                  <span className="bg-tool-surface border-activity-line absolute top-0 -left-[1.28rem] grid size-4 place-items-center rounded-full border">
                    <ToolIcon className="text-muted-foreground size-2.5" strokeWidth={1.5} />
                  </span>
                  <div className="flex min-w-0 items-center gap-1.5">
                    <span className={cn("min-w-0 flex-1 truncate", callFailed ? "text-destructive" : "text-foreground")}>{LABEL[call.toolName] ?? "Agent tool"}</span>
                    {detail && <span className="text-muted-foreground shrink-0">{detail}</span>}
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

function activityDetail(call: AgentToolCall): string | undefined {
  try {
    const meta = call.resultMetaJson ? (JSON.parse(call.resultMetaJson) as Record<string, unknown>) : {};
    if (call.toolName === "get_git_context") return `${Number(meta.changedCount ?? 0)} changed`;
    if (call.toolName === "get_run_diagnostics") return `run ${String(meta.runId ?? "—")}`;
    if (call.toolName === "inspect_symbols") return `${Number(meta.count ?? 0)} symbols`;
    if (call.toolName === "apply_patch_to_proposal") return "draft only · unchanged";
    if (call.toolName === "inspect_proposal") return `${Number(meta.fileCount ?? 0)} draft files`;
    if (typeof meta.count === "number") return String(meta.count);
    return undefined;
  } catch {
    return undefined;
  }
}

import { useEffect, useMemo, useState } from "react";
import { BookOpen, Braces, ChevronRight, CircleAlert, FolderSearch, GitBranch, Globe2, Loader2, Search, Sparkles } from "lucide-react";

import type { AgentToolCall } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAgentActivityStore } from "@/store/useAgentActivityStore";

const LABEL: Record<string, string> = {
  list_project_files: "Listed project files",
  search_project: "Searched project",
  inspect_symbols: "Inspected symbols",
  read_project_files: "Read project files",
  get_git_context: "Checked Git changes",
  get_run_diagnostics: "Read run diagnostics",
  web_search: "Searched the web",
};

const ACTIVE_LABEL: Record<string, string> = {
  list_project_files: "Listing project files…",
  search_project: "Searching project…",
  inspect_symbols: "Inspecting symbols…",
  read_project_files: "Reading project files…",
  get_git_context: "Checking Git changes…",
  get_run_diagnostics: "Reading run diagnostics…",
  web_search: "Searching the web…",
};

const EMPTY_CALLS: AgentToolCall[] = [];

export function AgentActivity({ messageId }: { messageId: number }) {
  const [open, setOpen] = useState(false);
  const calls = useAgentActivityStore((s) => s.callsByMessage[messageId] ?? EMPTY_CALLS);
  const ensureLoaded = useAgentActivityStore((s) => s.ensureLoaded);

  useEffect(() => {
    void ensureLoaded(messageId);
  }, [messageId, ensureLoaded]);

  const running = calls.some((call) => call.status === "requested" || call.status === "running");
  const failed = calls.filter((call) => call.status === "failed" || call.status === "blocked").length;
  const summary = useMemo(() => {
    if (running) {
      const active = [...calls].reverse().find((call) => call.status === "running" || call.status === "requested");
      return active ? (ACTIVE_LABEL[active.toolName] ?? "Using agent tool…") : "Exploring project…";
    }
    if (failed > 0) return `Activity needs attention · ${failed} failed`;
    return `Explored context · ${calls.length} action${calls.length === 1 ? "" : "s"}`;
  }, [calls, running, failed]);

  if (calls.length === 0) return null;

  return (
    <div className="border-border bg-tool-surface relative overflow-hidden rounded-lg border">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
        className="text-muted-foreground hover:bg-hover-surface hover:text-foreground flex h-9 w-full items-center gap-1.5 px-3 text-[11px]"
      >
        <ChevronRight className={cn("size-3.5 transition-transform", open && "rotate-90")} strokeWidth={1.5} />
        {running ? (
          <Loader2 className="text-primary size-3 animate-spin" strokeWidth={1.5} />
        ) : (
          <span className={cn("size-1.5 rounded-full", failed ? "bg-destructive" : "bg-success")} />
        )}
        <span>{summary}</span>
      </button>

      {open && (
        <ol className="border-activity-line mx-3 mb-2 ml-4 space-y-2 border-l py-1 pl-4" aria-label="Agent activity">
          {calls.map((call) => (
            <ActivityRow key={call.id} call={call} />
          ))}
        </ol>
      )}
    </div>
  );
}

function ActivityRow({ call }: { call: AgentToolCall }) {
  const icons: Record<string, typeof Search> = {
    list_project_files: FolderSearch,
    search_project: Search,
    inspect_symbols: Braces,
    read_project_files: BookOpen,
    get_git_context: GitBranch,
    get_run_diagnostics: CircleAlert,
    web_search: Globe2,
  };
  const Icon = icons[call.toolName] ?? Sparkles;
  const detail = activityDetail(call);
  const failed = call.status === "failed" || call.status === "blocked" || call.status === "cancelled";

  return (
    <li className="relative text-[11px]">
      <span className="bg-background border-activity-line absolute top-0.5 -left-[1.29rem] grid size-4 place-items-center rounded-full border">
        <Icon className="text-muted-foreground size-2.5" strokeWidth={1.5} />
      </span>
      <div className="flex min-w-0 items-center gap-1.5">
        <span className={failed ? "text-destructive" : "text-foreground"}>{LABEL[call.toolName] ?? "Agent tool"}</span>
        {detail && <span className="text-muted-foreground">· {detail}</span>}
        <span className="text-muted-foreground">· {call.status}</span>
        {call.durationMs !== null && <span className="text-muted-foreground">· {call.durationMs} ms</span>}
      </div>
      {failed && call.errorMessage && <p className="text-destructive mt-0.5 break-words">{call.errorMessage}</p>}
    </li>
  );
}

function activityDetail(call: AgentToolCall): string | undefined {
  try {
    const meta = call.resultMetaJson ? (JSON.parse(call.resultMetaJson) as Record<string, unknown>) : {};
    if (call.toolName === "get_git_context") {
      const branch = typeof meta.branch === "string" ? meta.branch : "detached";
      return `${branch}, ${Number(meta.changedCount ?? 0)} changed`;
    }
    if (call.toolName === "get_run_diagnostics") {
      const stage = typeof meta.failedStage === "string" ? `, ${meta.failedStage} failed` : "";
      return `run ${String(meta.runId ?? "—")}${stage}`;
    }
    if (call.toolName === "inspect_symbols") {
      return `${Number(meta.count ?? 0)} symbols in ${Number(meta.fileCount ?? 0)} files`;
    }
    if (typeof meta.count === "number") return String(meta.count);
    return undefined;
  } catch {
    return undefined;
  }
}

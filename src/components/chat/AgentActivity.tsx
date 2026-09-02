import { useEffect, useMemo, useRef, useState } from "react";
import { BookOpen, Braces, Check, ChevronRight, Circle, CircleAlert, FileCheck2, FileCode2, FilePlus2, FolderSearch, Gauge, GitBranch, Globe2, Hammer, ListChecks, Loader2, Map, MessageCircleQuestion, PencilLine, ScanSearch, Search, Sparkles, Terminal, Trash2 } from "lucide-react";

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
  inspect_project_paths: "Checked project paths",
  search_project_text: "Searched exact text",
  apply_patch_to_proposal: "Updated proposal draft",
  inspect_proposal: "Reviewed proposal draft",
  update_plan: "Updated plan",
  request_user_input: "Requested input",
  get_context_remaining: "Checked remaining capacity",
  web_search: "Searched the web",
  get_project_overview: "Surveyed the project",
  list_project_commands: "Checked configured commands",
  fetch_url: "Read an external page",
  create_file: "Added a file",
  patch_file: "Changed a file",
  replace_file: "Rewrote a file",
  delete_file: "Removed a file",
  verify_proposal: "Verified proposal",
  propose_changeset: "Submitted proposal",
};

const ACTIVE_LABEL: Record<string, string> = {
  list_project_files: "Listing project files…",
  search_project: "Searching project…",
  inspect_symbols: "Inspecting symbols…",
  read_project_files: "Reading project files…",
  get_git_context: "Checking Git changes…",
  get_run_diagnostics: "Reading run diagnostics…",
  inspect_project_paths: "Checking project paths…",
  search_project_text: "Searching exact text…",
  apply_patch_to_proposal: "Updating proposal draft…",
  inspect_proposal: "Reviewing proposal draft…",
  update_plan: "Updating plan…",
  request_user_input: "Waiting for your input…",
  get_context_remaining: "Checking remaining capacity…",
  web_search: "Searching the web…",
  get_project_overview: "Surveying the project…",
  list_project_commands: "Checking configured commands…",
  fetch_url: "Reading an external page…",
  create_file: "Adding a file…",
  patch_file: "Changing a file…",
  replace_file: "Rewriting a file…",
  delete_file: "Removing a file…",
  verify_proposal: "Running the project build…",
  propose_changeset: "Submitting proposal…",
};

const EMPTY_CALLS: AgentToolCall[] = [];

export function AgentActivity({ messageId }: { messageId: number }) {
  const [open, setOpen] = useState(false);
  const calls = useAgentActivityStore((s) => s.callsByMessage[messageId] ?? EMPTY_CALLS);
  const plan = useAgentActivityStore((s) => s.plansByMessage[messageId]);
  const thinking = useAgentActivityStore((s) => s.thinkingByMessage[messageId]);
  const status = useAgentActivityStore((s) => s.statusByMessage[messageId]);
  const round = useAgentActivityStore((s) => s.roundByMessage[messageId]);
  const ensureLoaded = useAgentActivityStore((s) => s.ensureLoaded);
  const narrationRef = useRef<HTMLParagraphElement>(null);

  useEffect(() => {
    void ensureLoaded(messageId);
  }, [messageId, ensureLoaded]);

  // Follow the narration as it streams, the way a terminal follows output.
  useEffect(() => {
    narrationRef.current?.scrollTo({ top: narrationRef.current.scrollHeight });
  }, [thinking]);

  // A turn is live from the moment the first round opens, not from the first
  // tool call: the seconds before that are exactly when a blank panel reads as
  // a hang.
  const running =
    round !== undefined ||
    calls.some((call) => call.status === "requested" || call.status === "running");
  const failed = calls.filter((call) => call.status === "failed" || call.status === "blocked").length;
  const summary = useMemo(() => {
    if (running) {
      // A retry takes precedence over every other label: it is the one state
      // where "Thinking…" would be actively wrong, and the user needs to know
      // the turn is waiting on the network rather than on the model.
      if (status) return status;
      const active = [...calls].reverse().find((call) => call.status === "running" || call.status === "requested");
      const doing = active ? (ACTIVE_LABEL[active.toolName] ?? "Using agent tool…") : "Thinking…";
      // No round number. `round N of 16` reads as a quota with N left, but 16
      // is a crash barrier that almost never fires, so the label showed
      // progress toward a failure the user was not approaching. The narration
      // beside this already says what is happening, and says it better.
      return doing;
    }
    if (failed > 0) return `Activity needs attention · ${failed} failed`;
    if (calls.length === 0 && plan) return `Working plan · ${plan.steps.length} steps`;
    return `Explored context · ${calls.length} action${calls.length === 1 ? "" : "s"}`;
  }, [calls, running, failed, plan, status]);

  if (calls.length === 0 && !plan && !thinking && !round && !status) return null;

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

      {/* Waiting on the network. Given its own line and the warning colour
          rather than being folded into the narration, because it is the one
          state where the turn is not progressing and the user may want to act
          — check the Wi-Fi, or stop and try later. */}
      {running && status && (
        <p
          role="status"
          className="border-warning/40 bg-warning/10 text-warning mx-3 mb-2 rounded-md border px-2 py-1.5 text-[11px] leading-relaxed"
        >
          {status}
        </p>
      )}

      {/* Live narration, shown while the turn runs and dropped when the durable
          answer arrives. It is never persisted, so it is deliberately quieter
          than the message it precedes. */}
      {running && thinking && (
        <p
          ref={narrationRef}
          aria-live="polite"
          className="text-muted-foreground mx-3 mb-2 max-h-24 overflow-y-auto whitespace-pre-wrap text-[11px] leading-relaxed"
        >
          {thinking}
        </p>
      )}

      {open && (
        <div className="mx-3 mb-2 space-y-2">
          {plan && (
            <ol className="space-y-1" aria-label="Agent plan">
              {plan.steps.map((step, index) => (
                <li key={`${index}-${step.step}`} className="text-muted-foreground flex items-center gap-1.5 text-[11px]">
                  {step.status === "completed" ? <Check className="text-success size-3" /> : step.status === "in_progress" ? <Loader2 className="text-primary size-3 animate-spin" /> : <Circle className="size-3" />}
                  <span>{step.step}</span>
                </li>
              ))}
            </ol>
          )}
          {calls.length > 0 && (
            <ol className="border-activity-line ml-1 space-y-2 border-l py-1 pl-4" aria-label="Agent activity">
              {calls.map((call) => <ActivityRow key={call.id} call={call} />)}
            </ol>
          )}
        </div>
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
    inspect_project_paths: FileCheck2,
    search_project_text: ScanSearch,
    apply_patch_to_proposal: PencilLine,
    inspect_proposal: FileCheck2,
    update_plan: ListChecks,
    request_user_input: MessageCircleQuestion,
    get_context_remaining: Gauge,
    web_search: Globe2,
    get_project_overview: Map,
    list_project_commands: Terminal,
    fetch_url: Globe2,
    create_file: FilePlus2,
    patch_file: PencilLine,
    replace_file: FileCode2,
    delete_file: Trash2,
    verify_proposal: Hammer,
    propose_changeset: FileCheck2,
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
    if (call.toolName === "apply_patch_to_proposal") return "draft only · project unchanged";
    if (call.toolName === "inspect_proposal") return `${Number(meta.fileCount ?? 0)} draft files`;
    if (["create_file", "patch_file", "replace_file", "delete_file"].includes(call.toolName)) {
      // The path this call touched comes from its own arguments. `resultMeta`
      // carries the whole draft's sorted path list, so reading the last entry
      // showed every edit as the alphabetically-last file in the draft —
      // ten distinct creates all rendered as "vite.config.ts".
      const args = call.argumentsJson ? (JSON.parse(call.argumentsJson) as Record<string, unknown>) : {};
      const path = typeof args.path === "string" ? args.path : undefined;
      const files = Number(meta.fileCount ?? 0);
      return path ? `${path} · ${files} in draft` : "draft only · project unchanged";
    }
    if (call.toolName === "get_project_overview") {
      const frameworks = Array.isArray(meta.frameworks) ? (meta.frameworks as string[]) : [];
      const files = Number(meta.fileCount ?? 0);
      return frameworks.length > 0 ? `${files} files · ${frameworks.join(", ")}` : `${files} files`;
    }
    if (call.toolName === "list_project_commands") {
      const configured = Array.isArray(meta.configured) ? (meta.configured as string[]) : [];
      return configured.length > 0 ? configured.join(", ") : "none configured";
    }
    if (call.toolName === "fetch_url") {
      return [meta.host, meta.status].filter(Boolean).join(" · ") || undefined;
    }
    if (call.toolName === "verify_proposal") {
      if (meta.ran !== true) return `not run · ${String(meta.reason ?? "unavailable")}`;
      const stage = String(meta.stage ?? "build");
      const seconds = Math.round(Number(meta.durationMs ?? 0) / 100) / 10;
      if (meta.timedOut === true) return `${stage} · timed out after ${seconds}s`;
      const verdict = meta.passed === true ? "passed" : `failed (exit ${String(meta.exitCode ?? "?")})`;
      return `${stage} ${verdict} · ${seconds}s`;
    }
    if (call.toolName === "propose_changeset") {
      const submitted = meta.submitted as { operations?: string[] } | undefined;
      const ops = submitted?.operations ?? [];
      return ops.length > 0 ? `${ops.length} edit${ops.length === 1 ? "" : "s"} · ${ops.join(", ")}` : "no edits";
    }
    if (typeof meta.count === "number") return String(meta.count);
    return undefined;
  } catch {
    return undefined;
  }
}

import { useEffect, useMemo, useState } from "react";
import { EyeOff, FileCode2, RefreshCw, Search, Settings2, ShieldAlert, X } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { MAX_CONTEXT_TOKENS } from "@/lib/constants";
import * as ipc from "@/lib/ipc";
import type { ContextRow, ExcludedReason, SelectionSource } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAppStore } from "@/store/useAppStore";
import { useChatStore } from "@/store/useChatStore";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useActiveProject } from "@/store/useProjectStore";

/**
 * §20 Files tab — disclosure only (AGENTS.md §15 "User control"; UX change
 * U8): the resolved set for the message being composed, every candidate
 * with its source, rank, and token count; exclude on discovered rows;
 * dropped candidates; withheld files; then the recorded set of the last
 * message sent. Explicit context files are chosen in the composer; exclusions and deny
 * patterns are managed in Project Settings → Context.
 *
 * Section 20: status is a word first; the colour only reinforces it.
 */
interface FilesTabProps {
  latestMessageId?: number;
}

export function FilesTab({ latestMessageId }: FilesTabProps) {
  const project = useActiveProject();

  if (!project) {
    return (
      <EmptyState
        icon={Search}
        title="No project selected"
        description="Choose a project to see the files sent as context."
      />
    );
  }

  return (
    <FilesTabContent
      key={project.id}
      projectId={project.id}
      discoveryEnabled={project.discoveryEnabled}
      latestMessageId={latestMessageId}
    />
  );
}

/** `pinned` is also the stored value for explicit per-message context. */
const SOURCE_LABEL: Record<SelectionSource, string> = {
  pinned: "selected",
  error_trace: "error trace",
  changeset: "changeset",
  search: "search",
  symbol_map: "symbol map",
  agent_search: "agent search",
  agent_read: "agent read",
};

const SOURCE_BADGE: Record<SelectionSource, "accent" | "success" | "warning" | "info" | "default"> =
  {
    pinned: "accent",
    error_trace: "warning",
    changeset: "info",
    search: "default",
    symbol_map: "default",
    agent_search: "info",
    agent_read: "accent",
  };

const REASON_WORDS: Record<ExcludedReason, string> = {
  user_excluded: "excluded by you",
  denylisted: "withheld — Secret protection",
  over_file_limit: "over the file limit",
  over_token_limit: "over the token limit",
  unreadable: "could not be read",
};

interface FilesTabContentProps {
  projectId: number;
  discoveryEnabled: boolean;
  latestMessageId?: number;
}

function FilesTabContent({ projectId, discoveryEnabled, latestMessageId }: FilesTabContentProps) {
  const maxTokens = useAppStore((s) => s.settings?.guards.maxContextTokens ?? MAX_CONTEXT_TOKENS);
  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const preview = useContextStore((s) => s.preview);
  const previewing = useContextStore((s) => s.previewing);
  const previewError = useContextStore((s) => s.previewError);
  const unavailable = useContextStore((s) => s.unavailable);
  const draft = useContextStore((s) => s.draft);
  const contextFiles = useContextStore((s) => s.contextFiles);
  const storeProjectId = useContextStore((s) => s.projectId);
  const setDraft = useContextStore((s) => s.setDraft);
  const refresh = useContextStore((s) => s.refresh);
  const removeContextFile = useContextStore((s) => s.removeContextFile);
  const bumpRules = useContextStore((s) => s.bumpRules);
  const [rulePending, setRulePending] = useState<string | null>(null);
  const [ruleError, setRuleError] = useState<string | null>(null);
  const [excluded, setExcluded] = useState<{ path: string; ruleId: number } | null>(null);

  // Opening the tab for a project the store has not previewed yet runs the
  // preview on whatever draft is current.
  useEffect(() => {
    if (storeProjectId !== projectId) setDraft(projectId, activeConversationId, draft);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId]);

  async function exclude(path: string) {
    setRulePending(path);
    setRuleError(null);
    try {
      const rule = await ipc.addContextRule(projectId, "exclude", path);
      setExcluded({ path, ruleId: rule.id });
      bumpRules();
    } catch (e) {
      setRuleError(ipc.describeError(e));
    } finally {
      setRulePending(null);
    }
  }

  async function undoExclude() {
    if (!excluded) return;
    setRulePending(excluded.path);
    try {
      await ipc.removeContextRule(excluded.ruleId);
      setExcluded(null);
      setRuleError(null);
      bumpRules();
    } catch (e) {
      setRuleError(ipc.describeError(e));
    } finally {
      setRulePending(null);
    }
  }

  const included = useMemo(() => (preview?.rows ?? []).filter((r) => r.included), [preview]);
  const dropped = useMemo(
    () =>
      (preview?.rows ?? []).filter(
        (r) => !r.included && r.excludedReason !== "denylisted" && r.excludedReason !== "user_excluded",
      ),
    [preview],
  );
  const userExcluded = useMemo(
    () => (preview?.rows ?? []).filter((r) => r.excludedReason === "user_excluded"),
    [preview],
  );
  const selectedSet = useMemo(() => new Set(contextFiles), [contextFiles]);
  const over = (preview?.totalTokens ?? 0) > maxTokens;

  return (
    <ScrollArea className="h-full">
      <div className="flex flex-col gap-4 p-3">
        <DiscoveryStatus
          enabled={discoveryEnabled}
          unavailable={unavailable}
          onRetry={() => void refresh()}
          onOpenContextSettings={() => openProjectSettings(projectId, "context")}
        />

        <p className="text-muted-foreground text-xs">Selected context and exclusions apply immediately.</p>
        {excluded && (
          <div role="status" className="border-border bg-muted flex items-center gap-2 rounded-md border px-2 py-1.5 text-sm">
            <span className="min-w-0 flex-1 truncate">Excluded {excluded.path} from future requests.</span>
            <Button size="sm" variant="ghost" className="h-6" disabled={rulePending !== null} onClick={() => void undoExclude()}>Undo</Button>
          </div>
        )}
        {ruleError && <p role="alert" className="text-destructive text-sm">{ruleError}</p>}

        <section className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-foreground text-ui font-medium">
              {draft.trim() || contextFiles.length > 0 ? "Context for this message" : "Context preview"}
            </h3>
            <span
              className={cn("font-mono text-[11px]", over ? "text-destructive" : "text-muted-foreground")}
              title="Estimated context tokens against the limit"
            >
              {previewing && <span className="mr-1">…</span>}
              {(preview?.totalTokens ?? 0).toLocaleString()} / {maxTokens.toLocaleString()} tokens
            </span>
          </div>

          {previewError ? (
            <p className="text-destructive text-ui">{previewError}</p>
          ) : preview === null && previewing ? (
            <p className="text-muted-foreground text-ui">Resolving…</p>
          ) : included.length === 0 ? (
            <p className="text-muted-foreground text-ui">
              {discoveryEnabled
                ? "Nothing yet. Type a request and relevant files will appear here, or add a file from the composer to include it explicitly."
                : "Nothing yet. Add project files to context from the composer using + or @."}
            </p>
          ) : (
            <ul className="divide-border divide-y">
              {included.map((row, index) => (
                <ResolvedRow
                  key={`${row.path}:${row.lines?.join("-") ?? "all"}`}
                  row={row}
                  rank={row.source === "search" ? index + 1 : null}
                  selected={selectedSet.has(row.path)}
                  onRemoveContext={() => removeContextFile(row.path)}
                  onExclude={() => void exclude(row.path)}
                  excludePending={rulePending === row.path}
                />
              ))}
            </ul>
          )}
        </section>

        {preview && preview.withheld.length > 0 && <WithheldNotice withheld={preview.withheld} />}

        {dropped.length > 0 && <DroppedSection rows={dropped} />}

        {userExcluded.length > 0 && (
          <p className="text-muted-foreground text-ui">
            {userExcluded.length} discovered file{userExcluded.length === 1 ? "" : "s"} left out by
            your exclusions —{" "}
            <button
              type="button"
              className="hover:text-foreground underline underline-offset-2"
              onClick={() => openProjectSettings(projectId, "context")}
            >
              manage
            </button>
            .
          </p>
        )}

        {latestMessageId !== undefined && <LastSentSection messageId={latestMessageId} />}
      </div>
    </ScrollArea>
  );
}

function DiscoveryStatus({
  enabled,
  unavailable,
  onRetry,
  onOpenContextSettings,
}: {
  enabled: boolean;
  unavailable: string | null;
  onRetry: () => void;
  onOpenContextSettings: () => void;
}) {
  const settingsButton = (
    <Button
      size="sm"
      variant="ghost"
      className="text-muted-foreground hover:text-foreground h-6 shrink-0 px-1.5"
      onClick={onOpenContextSettings}
      title="Project settings → Files & privacy"
    >
      <Settings2 className="size-3.5" strokeWidth={1.5} />
    </Button>
  );
  if (!enabled) {
    return (
      <div className="text-muted-foreground flex items-center gap-2 text-ui">
        <FileCode2 className="size-3.5 shrink-0" strokeWidth={1.5} />
        <span className="min-w-0 flex-1">
          Discovery is off for this project — selected context only.
        </span>
        {settingsButton}
      </div>
    );
  }
  if (unavailable) {
    return (
      <div className="border-warning/40 bg-warning/10 text-warning flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui">
        <ShieldAlert className="mt-0.5 size-3.5 shrink-0" strokeWidth={1.5} />
        <div className="min-w-0 flex-1">
          <p className="font-medium">Discovery unavailable — selected context only.</p>
          <p className="text-xs break-words">{unavailable}</p>
        </div>
        <Button size="sm" variant="ghost" className="h-6 shrink-0 px-1.5" onClick={onRetry}>
          <RefreshCw className="size-3.5" strokeWidth={1.5} />
          Retry
        </Button>
      </div>
    );
  }
  return (
    <div className="text-muted-foreground flex items-center gap-2 text-ui">
      <span className="min-w-0 flex-1">Automatic file discovery is on for this project.</span>
      {settingsButton}
    </div>
  );
}

function ResolvedRow({
  row,
  rank,
  selected,
  onRemoveContext,
  onExclude,
  excludePending,
}: {
  row: ContextRow;
  rank: number | null;
  selected: boolean;
  onRemoveContext: () => void;
  onExclude: () => void;
  excludePending: boolean;
}) {
  const isMap = row.source === "symbol_map";
  return (
    <li className="flex items-center gap-2 py-1.5 text-ui">
      <Badge variant={SOURCE_BADGE[row.source]} className="shrink-0">
        {SOURCE_LABEL[row.source]}
      </Badge>
      <span className="min-w-0 flex-1 truncate font-mono text-[12px]" title={row.path}>
        {row.path}
        {row.lines && (
          <span className="text-muted-foreground">
            {" "}
            :{row.lines[0]}–{row.lines[1]}
          </span>
        )}
      </span>
      {rank !== null && (
        <span className="text-muted-foreground shrink-0 font-mono text-[11px]">#{rank}</span>
      )}
      <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
        {row.tokenCount.toLocaleString()}
      </span>
      {selected ? (
        <Button
          variant="ghost"
          size="icon"
          className="size-6 shrink-0"
          aria-label={`Remove ${row.path} from context`}
          title="Remove from this message's context"
          onClick={onRemoveContext}
        >
          <X className="size-3.5" strokeWidth={1.5} />
        </Button>
      ) : !isMap && row.source !== "pinned" ? (
        <Button
          variant="ghost"
          size="icon"
          className="size-6 shrink-0"
          aria-label={`Exclude ${row.path}`}
          title="Exclude — never send this file"
          onClick={onExclude}
          disabled={excludePending}
        >
          <EyeOff className="size-3.5" strokeWidth={1.5} />
        </Button>
      ) : null}
    </li>
  );
}

function WithheldNotice({ withheld }: { withheld: ipc.WithheldFile[] }) {
  return (
    <div className="border-warning/40 bg-warning/10 text-warning rounded-md border px-2 py-1.5 text-ui">
      <p className="font-medium">
        {withheld.length} file{withheld.length === 1 ? "" : "s"} withheld by Secret protection
      </p>
      <ul className="mt-1 space-y-0.5 font-mono text-[11px]">
        {withheld.map((w) => (
          <li key={w.path} className="truncate" title={`${w.path} — ${w.pattern}`}>
            {w.path} <span className="opacity-70">— {w.pattern}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function DroppedSection({ rows }: { rows: ContextRow[] }) {
  return (
    <details className="group">
      <summary className="text-muted-foreground hover:text-foreground cursor-pointer text-ui">
        {rows.length} candidate{rows.length === 1 ? "" : "s"} dropped for the limits
      </summary>
      <ul className="divide-border mt-1 divide-y">
        {rows.map((row) => (
          <li key={`${row.path}:${row.lines?.join("-") ?? "all"}`} className="flex items-center gap-2 py-1 text-ui">
            <span className="text-muted-foreground min-w-0 flex-1 truncate font-mono text-[12px]">{row.path}</span>
            <span className="text-muted-foreground shrink-0 text-[11px]">
              {row.excludedReason ? REASON_WORDS[row.excludedReason] : ""}
            </span>
            <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
              {row.tokenCount.toLocaleString()}
            </span>
          </li>
        ))}
      </ul>
    </details>
  );
}

function LastSentSection({ messageId }: { messageId: number }) {
  const [selection, error] = useSelection(messageId);
  const includedRows = useMemo(() => (selection ?? []).filter((row) => row.included), [selection]);
  const withheldRows = useMemo(
    () => (selection ?? []).filter((row) => !row.included && row.excludedReason === "denylisted"),
    [selection],
  );
  const droppedCount = useMemo(
    () =>
      (selection ?? []).filter(
        (row) => !row.included && row.excludedReason !== "denylisted" && row.excludedReason !== "user_excluded",
      ).length,
    [selection],
  );

  return (
    <section className="flex flex-col gap-2">
      <h3 className="text-foreground text-ui font-medium">Last sent</h3>
      {error ? (
        <p className="text-destructive text-ui">{error}</p>
      ) : selection === null ? (
        <p className="text-muted-foreground text-ui">Loading…</p>
      ) : includedRows.length === 0 ? (
        <p className="text-muted-foreground text-ui">No files were sent with this message.</p>
      ) : (
        <>
          <ul className="divide-border divide-y">
            {includedRows.map((row) => (
              <li key={row.id} className="flex items-center gap-2 py-1.5 text-ui">
                <Badge variant={SOURCE_BADGE[row.source]} className="shrink-0">
                  {SOURCE_LABEL[row.source]}
                </Badge>
                <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{row.path}</span>
                <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
                  {row.tokenCount.toLocaleString()}
                </span>
              </li>
            ))}
          </ul>
          {droppedCount > 0 && (
            <p className="text-muted-foreground text-ui">
              {droppedCount} candidate{droppedCount === 1 ? "" : "s"} dropped for the limits.
            </p>
          )}
          {withheldRows.length > 0 && (
            <WithheldNotice
              withheld={withheldRows.map((r) => ({ path: r.path, pattern: r.denylistPattern ?? "denylist" }))}
            />
          )}
        </>
      )}
    </section>
  );
}

function useSelection(messageId: number): [ipc.ContextSelection[] | null, string | null] {
  const [state, setState] = useState<[ipc.ContextSelection[] | null, string | null]>([
    null,
    null,
  ]);
  useEffect(() => {
    let cancelled = false;
    setState([null, null]);
    const load = () => ipc
      .getContextSelection(messageId)
      .then((rows) => {
        if (!cancelled) setState([rows, null]);
      })
      .catch((e) => {
        if (!cancelled) setState([null, ipc.describeError(e)]);
      });
    void load();
    const listeners = Promise.all([
      ipc.onAgentToolStarted((event) => { if (event.messageId === messageId) void load(); }),
      ipc.onAgentToolCompleted((event) => { if (event.messageId === messageId) void load(); }),
    ]);
    return () => {
      cancelled = true;
      void listeners.then((items) => items.forEach((off) => off()));
    };
  }, [messageId]);
  return state;
}

import { useCallback, useEffect, useMemo, useState } from "react";
import { PinIcon, PinOffIcon, Search } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { ScrollArea } from "@/components/ui/scroll-area";
import { MAX_CONTEXT_TOKENS } from "@/lib/constants";
import * as ipc from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useActiveProject } from "@/store/useProjectStore";

/** Debounce for the "Pin a file" search, matching keystroke pacing elsewhere. */
const FILE_SEARCH_DEBOUNCE_MS = 200;

/**
 * §20 Files tab, Phase 2 form (AGENTS.md §15/§20, prompts/phase-2-chat-and-diff.md W6).
 *
 * `latestMessageId` is an integration seam: this component owns no chat state
 * (a parallel W5 effort owns `useChatStore`), so the "Last sent" section is
 * driven entirely by an optional prop rather than a store read. When absent,
 * that section simply does not render. Wire it up by passing the active
 * conversation's most recent message id once `useChatStore` exists.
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
        description="Choose a project to see and pin files sent as context."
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

interface FilesTabContentProps {
  projectId: number;
  discoveryEnabled: boolean;
  latestMessageId?: number;
}

function FilesTabContent({
  projectId,
  discoveryEnabled,
  latestMessageId,
}: FilesTabContentProps) {
  const [rules, setRules] = useState<ipc.ContextRule[] | null>(null);
  const [preview, setPreview] = useState<ipc.ContextPreviewEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pinBusyId, setPinBusyId] = useState<number | null>(null);

  const loadPins = useCallback(async () => {
    try {
      const [nextRules, nextPreview] = await Promise.all([
        ipc.listContextRules(projectId),
        ipc.previewContext(projectId),
      ]);
      setRules(nextRules);
      setPreview(nextPreview);
      setError(null);
    } catch (e) {
      setError(ipc.describeError(e));
    }
  }, [projectId]);

  useEffect(() => {
    void loadPins();
  }, [loadPins]);

  const pins = useMemo(
    () => (rules ?? []).filter((rule) => rule.kind === "pin"),
    [rules],
  );

  const previewByPath = useMemo(() => {
    const map = new Map<string, ipc.ContextPreviewEntry>();
    for (const entry of preview ?? []) map.set(entry.path, entry);
    return map;
  }, [preview]);

  const totalTokens = useMemo(
    () =>
      (preview ?? []).reduce(
        (sum, entry) => sum + (entry.included ? entry.tokenCount : 0),
        0,
      ),
    [preview],
  );

  const handlePin = useCallback(
    async (path: string) => {
      try {
        await ipc.addContextRule(projectId, "pin", path);
        await loadPins();
      } catch (e) {
        setError(ipc.describeError(e));
      }
    },
    [projectId, loadPins],
  );

  const handleUnpin = useCallback(
    async (rule: ipc.ContextRule) => {
      setPinBusyId(rule.id);
      try {
        await ipc.removeContextRule(rule.id);
        await loadPins();
      } catch (e) {
        setError(ipc.describeError(e));
      } finally {
        setPinBusyId(null);
      }
    },
    [loadPins],
  );

  return (
    <ScrollArea className="h-full">
      <div className="flex flex-col gap-4 p-3">
        <DiscoveryStatus enabled={discoveryEnabled} />

        {error && (
          <p className="border-destructive/40 bg-destructive/10 text-destructive rounded-md border px-2 py-1.5 text-ui">
            {error}
          </p>
        )}

        <PinnedSection
          pins={pins}
          previewByPath={previewByPath}
          totalTokens={totalTokens}
          loading={rules === null || preview === null}
          onUnpin={handleUnpin}
          unpinningId={pinBusyId}
        />

        <PinFileSearch projectId={projectId} pinnedPaths={pins.map((p) => p.pattern)} onPin={handlePin} />

        {latestMessageId !== undefined && (
          <LastSentSection messageId={latestMessageId} />
        )}
      </div>
    </ScrollArea>
  );
}

function DiscoveryStatus({ enabled }: { enabled: boolean }) {
  return (
    <p className="text-muted-foreground text-ui">
      Automatic file discovery is {enabled ? "on" : "off"} for this project.
    </p>
  );
}

interface PinnedSectionProps {
  pins: ipc.ContextRule[];
  previewByPath: Map<string, ipc.ContextPreviewEntry>;
  totalTokens: number;
  loading: boolean;
  unpinningId: number | null;
  onUnpin: (rule: ipc.ContextRule) => void;
}

function PinnedSection({
  pins,
  previewByPath,
  totalTokens,
  loading,
  unpinningId,
  onUnpin,
}: PinnedSectionProps) {
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-center justify-between">
        <h3 className="text-foreground text-ui font-medium">Pinned</h3>
        <span className="text-muted-foreground font-mono text-[11px]">
          {totalTokens.toLocaleString()} / {MAX_CONTEXT_TOKENS.toLocaleString()} tokens
        </span>
      </div>

      {loading ? (
        <p className="text-muted-foreground text-ui">Loading…</p>
      ) : pins.length === 0 ? (
        <p className="text-muted-foreground text-ui">
          No files pinned yet. Pin a file below to always send it as context.
        </p>
      ) : (
        <ul className="divide-border divide-y">
          {pins.map((rule) => {
            const entry = previewByPath.get(rule.pattern);
            return (
              <li
                key={rule.id}
                className="flex items-center gap-2 py-1.5 text-ui"
              >
                <span className="min-w-0 flex-1 truncate font-mono text-[12px]">
                  {rule.pattern}
                </span>
                {entry && !entry.included && (
                  <Badge variant="warning">excluded</Badge>
                )}
                <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
                  {entry ? entry.tokenCount.toLocaleString() : "…"}
                </span>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-6 shrink-0"
                  aria-label={`Unpin ${rule.pattern}`}
                  disabled={unpinningId === rule.id}
                  onClick={() => onUnpin(rule)}
                >
                  <PinOffIcon className="size-3.5" strokeWidth={1.5} />
                </Button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

interface PinFileSearchProps {
  projectId: number;
  pinnedPaths: string[];
  onPin: (path: string) => void;
}

function PinFileSearch({ projectId, pinnedPaths, onPin }: PinFileSearchProps) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<ipc.ProjectFileEntry[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const timer = setTimeout(() => {
      void ipc
        .listProjectFiles(projectId, query)
        .then((entries) => {
          if (!cancelled) {
            setResults(entries);
            setError(null);
          }
        })
        .catch((e) => {
          if (!cancelled) setError(ipc.describeError(e));
        });
    }, FILE_SEARCH_DEBOUNCE_MS);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [projectId, query]);

  const pinnedSet = useMemo(() => new Set(pinnedPaths), [pinnedPaths]);

  return (
    <section className="flex flex-col gap-2">
      <h3 className="text-foreground text-ui font-medium">Pin a file</h3>
      <Command shouldFilter={false} className="border-border rounded-md border">
        <CommandInput
          placeholder="Search project files…"
          value={query}
          onValueChange={setQuery}
        />
        <CommandList>
          {error ? (
            <CommandEmpty>{error}</CommandEmpty>
          ) : results.length === 0 ? (
            <CommandEmpty>No matching files</CommandEmpty>
          ) : (
            results.map((entry) => {
              const alreadyPinned = pinnedSet.has(entry.path);
              const disabled = entry.denylisted || alreadyPinned;
              return (
                <CommandItem
                  key={entry.path}
                  value={entry.path}
                  disabled={disabled}
                  onSelect={() => {
                    if (!disabled) onPin(entry.path);
                  }}
                  className={cn(entry.denylisted && "opacity-50")}
                >
                  <PinIcon className="size-3.5 shrink-0" strokeWidth={1.5} />
                  <span className="min-w-0 flex-1 truncate font-mono text-[12px]">
                    {entry.path}
                  </span>
                  {entry.denylisted ? (
                    <span className="text-muted-foreground shrink-0 text-[11px]">
                      protected — cannot be sent
                    </span>
                  ) : alreadyPinned ? (
                    <span className="text-muted-foreground shrink-0 text-[11px]">
                      pinned
                    </span>
                  ) : null}
                </CommandItem>
              );
            })
          )}
        </CommandList>
      </Command>
    </section>
  );
}

function LastSentSection({ messageId }: { messageId: number }) {
  const [selection, setSelection] = useState<ipc.ContextSelection[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setSelection(null);
    ipc
      .getContextSelection(messageId)
      .then((rows) => {
        if (!cancelled) {
          setSelection(rows);
          setError(null);
        }
      })
      .catch((e) => {
        if (!cancelled) setError(ipc.describeError(e));
      });
    return () => {
      cancelled = true;
    };
  }, [messageId]);

  const withheldCount = useMemo(
    () =>
      (selection ?? []).filter(
        (row) => !row.included && row.excludedReason === "denylisted",
      ).length,
    [selection],
  );

  const includedRows = useMemo(
    () => (selection ?? []).filter((row) => row.included),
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
                <span className="min-w-0 flex-1 truncate font-mono text-[12px]">
                  {row.path}
                </span>
                <Badge variant="accent">{row.source}</Badge>
                <span className="text-muted-foreground shrink-0 font-mono text-[11px]">
                  {row.tokenCount.toLocaleString()}
                </span>
              </li>
            ))}
          </ul>
          {withheldCount > 0 && (
            <p className="border-warning/40 bg-warning/10 text-warning rounded-md border px-2 py-1.5 text-ui">
              {withheldCount} file{withheldCount === 1 ? "" : "s"} withheld
            </p>
          )}
        </>
      )}
    </section>
  );
}

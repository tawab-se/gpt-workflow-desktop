import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, GitCompare, WrapText } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea, ScrollBar } from "@/components/ui/scroll-area";
import type { ChangesetDiff, ChangesetStatus, EditOp, FileDiff } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useChangesetStore } from "@/store/useChangesetStore";
import { useLayoutStore } from "@/store/useLayoutStore";

import { FileDiffView } from "./FileDiffView";
import { SAMPLE_CHANGESET_DIFF } from "./sampleDiff";

/** Section 20: never colour alone — see the same note in SidePanel.tsx. */
const OP_META: Record<EditOp, { letter: string; label: string; badge: "success" | "accent" | "destructive" }> = {
  create: { letter: "A", label: "Added", badge: "success" },
  replace: { letter: "M", label: "Modified", badge: "accent" },
  patch: { letter: "M", label: "Modified", badge: "accent" },
  delete: { letter: "D", label: "Deleted", badge: "destructive" },
};

/** The tab can show a superseded or applied diff; the word says which. */
const STATUS_BADGE: Record<ChangesetStatus, "accent" | "success" | "default" | "destructive"> = {
  proposed: "accent",
  applied: "success",
  rejected: "default",
  superseded: "default",
  invalid: "destructive",
};

interface DirGroup {
  dir: string;
  files: FileDiff[];
}

function groupByDirectory(files: FileDiff[]): DirGroup[] {
  const groups = new Map<string, FileDiff[]>();
  for (const file of files) {
    const slash = file.path.lastIndexOf("/");
    const dir = slash === -1 ? "" : file.path.slice(0, slash);
    const list = groups.get(dir);
    if (list) list.push(file);
    else groups.set(dir, [file]);
  }
  return Array.from(groups, ([dir, list]) => ({
    dir,
    files: [...list].sort((a, b) => a.path.localeCompare(b.path)),
  })).sort((a, b) => a.dir.localeCompare(b.dir));
}

/**
 * `?diffPreview` dev flag (W7). `import.meta.env.PROD` is a build-time
 * constant Vite inlines and dead-code-eliminates, so the sample data and this
 * whole branch are compiled out of a release build — not just skipped at
 * runtime — no matter what ends up in the URL.
 */
function useDiffPreviewSample(): ChangesetDiff | null {
  return useMemo(() => {
    if (import.meta.env.PROD) return null;
    const params = new URLSearchParams(window.location.search);
    return params.has("diffPreview") ? SAMPLE_CHANGESET_DIFF : null;
  }, []);
}

/**
 * AGENTS.md section 20's Diff tab. Shows the changeset `useChangesetStore`
 * holds as active — auto-selected when a proposal arrives, or chosen via a
 * card's "View diff" — and falls back to the dev-only `?diffPreview` sample
 * so the component stays verifiable with no backend.
 */
export function DiffPanel() {
  const inspectorExpanded = useLayoutStore((s) => s.inspectorExpanded);
  const sample = useDiffPreviewSample();
  const diff = useChangesetStore((s) => s.diff);
  const diffLoading = useChangesetStore((s) => s.diffLoading);
  const diffError = useChangesetStore((s) => s.diffError);
  const activeDiffId = useChangesetStore((s) => s.activeDiffId);
  const activeView = useChangesetStore((s) =>
    activeDiffId === null ? undefined : s.views[activeDiffId],
  );
  const data = diff ?? sample;

  const [splitView, setSplitView] = useState(false);
  const [wrap, setWrap] = useState(false);
  const [selectedPath, setSelectedPath] = useState<string | null>(
    data?.files[0]?.path ?? null,
  );

  const groups = useMemo(() => groupByDirectory(data?.files ?? []), [data]);
  const flatFiles = useMemo(() => groups.flatMap((g) => g.files), [groups]);

  // Keep the selection valid when the changeset changes (a new one arrives,
  // or the dev sample toggles in/out).
  useEffect(() => {
    if (flatFiles.length === 0) {
      setSelectedPath(null);
      return;
    }
    if (!flatFiles.some((f) => f.path === selectedPath)) {
      setSelectedPath(flatFiles[0].path);
    }
    // Only re-run when the file set itself changes, not on every selection.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [flatFiles]);

  if (!data) {
    if (diffLoading) {
      return <EmptyState icon={GitCompare} title="Loading diff…" />;
    }
    if (diffError) {
      return (
        <EmptyState
          icon={GitCompare}
          title="The diff could not be generated"
          description={diffError}
          action={
            activeDiffId !== null ? (
              <Button
                size="sm"
                variant="outline"
                onClick={() => void useChangesetStore.getState().selectDiff(activeDiffId)}
              >
                Try again
              </Button>
            ) : undefined
          }
        />
      );
    }
    return (
      <EmptyState
        icon={GitCompare}
        title="Nothing to review"
        description="No proposed change to review — ask for a change in the chat."
      />
    );
  }

  const selectedFile = flatFiles.find((f) => f.path === selectedPath) ?? null;
  const selectedIndex = flatFiles.findIndex((file) => file.path === selectedPath);

  return (
    <div className="flex h-full min-w-0">
      <FileList
        groups={groups}
        selectedPath={selectedPath}
        onSelect={setSelectedPath}
        expanded={inspectorExpanded}
      />

      <div className="flex min-w-0 flex-1 flex-col">
        <div className="border-border flex shrink-0 items-center gap-2 border-b px-3 py-2">
          <p className="text-muted-foreground min-w-0 flex-1 truncate text-ui">
            {data.summary}
          </p>
          {activeView && diff && (
            <Badge variant={STATUS_BADGE[activeView.changeset.status]} className="shrink-0">
              {activeView.changeset.status}
            </Badge>
          )}
          {flatFiles.length > 0 && (
            <div className="text-muted-foreground flex items-center gap-1 text-xs">
              <Button variant="ghost" size="icon" className="size-7" aria-label="Previous changed file" disabled={selectedIndex <= 0} onClick={() => setSelectedPath(flatFiles[selectedIndex - 1]?.path ?? null)}><ChevronLeft className="size-3.5" /></Button>
              <span>{selectedIndex + 1} of {flatFiles.length}</span>
              <Button variant="ghost" size="icon" className="size-7" aria-label="Next changed file" disabled={selectedIndex < 0 || selectedIndex >= flatFiles.length - 1} onClick={() => setSelectedPath(flatFiles[selectedIndex + 1]?.path ?? null)}><ChevronRight className="size-3.5" /></Button>
            </div>
          )}
          <div role="group" aria-label="Diff layout" className="border-border flex rounded-md border p-0.5">
            <Button variant={!splitView ? "secondary" : "ghost"} size="sm" className="h-6 px-2" aria-pressed={!splitView} onClick={() => setSplitView(false)}>Unified</Button>
            <Button variant={splitView ? "secondary" : "ghost"} size="sm" className="h-6 px-2" aria-pressed={splitView} onClick={() => setSplitView(true)}>Split</Button>
          </div>
          <Button
            variant={wrap ? "secondary" : "ghost"}
            size="sm"
            className="h-7 gap-1.5 px-2"
            onClick={() => setWrap((v) => !v)}
            aria-pressed={wrap}
          >
            <WrapText className="size-3.5" strokeWidth={1.5} />
            Wrap
          </Button>
        </div>

        <ScrollArea className="min-h-0 flex-1">
          {selectedFile ? (
            <FileDiffView
              key={selectedFile.path}
              file={selectedFile}
              splitView={splitView}
              wrap={wrap}
            />
          ) : (
            <EmptyState icon={GitCompare} title="No file selected" />
          )}
          {!wrap && <ScrollBar orientation="horizontal" />}
        </ScrollArea>
      </div>
    </div>
  );
}

function FileList({
  groups,
  selectedPath,
  onSelect,
  expanded,
}: {
  groups: DirGroup[];
  selectedPath: string | null;
  onSelect: (path: string) => void;
  expanded: boolean;
}) {
  const flatFiles = useMemo(() => groups.flatMap((g) => g.files), [groups]);
  const listRef = useRef<HTMLDivElement>(null);

  // Up/Down moves the selection between files (wrapping is deliberately not
  // supported — there is no natural "next" file after the last one). Enter
  // re-confirms the current selection so keyboard-only use never feels stuck.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (flatFiles.length === 0) return;
    const index = flatFiles.findIndex((f) => f.path === selectedPath);

    if (e.key === "ArrowDown") {
      e.preventDefault();
      const next = flatFiles[Math.min(flatFiles.length - 1, index + 1)];
      if (next) onSelect(next.path);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      const prev = flatFiles[Math.max(0, index - 1)];
      if (prev) onSelect(prev.path);
    } else if (e.key === "Enter" && selectedPath) {
      e.preventDefault();
      onSelect(selectedPath);
    }
  };

  return (
    <div className={cn("border-border shrink-0 border-r", expanded ? "w-64" : "w-44")}>
      <ScrollArea className="h-full">
        <div
          ref={listRef}
          role="listbox"
          aria-label="Changed files"
          aria-activedescendant={selectedPath ? `diff-file-${selectedPath}` : undefined}
          tabIndex={0}
          onKeyDown={onKeyDown}
          className="outline-none"
        >
          {groups.map((group) => (
            <div key={group.dir || "."}>
              <p className="text-muted-foreground bg-muted/50 sticky top-0 truncate px-3 py-1 font-mono text-[11px]">
                {group.dir || "."}
              </p>
              {group.files.map((file) => {
                const meta = OP_META[file.op];
                const selected = file.path === selectedPath;
                const name = file.path.slice(file.path.lastIndexOf("/") + 1);
                return (
                  <button
                    key={file.path}
                    id={`diff-file-${file.path}`}
                    type="button"
                    role="option"
                    aria-selected={selected}
                    onClick={() => onSelect(file.path)}
                    className={cn(
                      "flex w-full items-center gap-2 px-3 py-1.5 text-left outline-none",
                      selected
                        ? "bg-accent text-foreground outline-ring/70 outline-1 -outline-offset-1"
                        : "hover:bg-accent/50 text-muted-foreground",
                    )}
                  >
                    <Badge variant={meta.badge} className="shrink-0" title={meta.label}>
                      {meta.letter}
                    </Badge>
                    <span className="min-w-0 flex-1 truncate font-mono text-ui">
                      {name}
                    </span>
                    <span className="shrink-0 font-mono text-[11px]">
                      <span className="text-success">+{file.additions}</span>{" "}
                      <span className="text-destructive">-{file.deletions}</span>
                    </span>
                  </button>
                );
              })}
            </div>
          ))}
        </div>
      </ScrollArea>
    </div>
  );
}

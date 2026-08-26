import { useEffect, useMemo, useState } from "react";
import { Check, FileCode2, Loader2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import * as ipc from "@/lib/ipc";
import { cn } from "@/lib/utils";

/** Debounce for the file search, matching keystroke pacing elsewhere. */
const SEARCH_DEBOUNCE_MS = 200;

/**
 * The context file picker: a searchable multi-select over the
 * project's files. Denylisted files are shown greyed and cannot be chosen —
 * section 15's rule holds for explicit context exactly as it does for pins.
 */
interface ContextFilesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  projectId: number;
  /** Already selected — shown ticked and not offered again. */
  selectedPaths: string[];
  onAdd: (paths: string[]) => void;
}

export function ContextFilesDialog({
  open,
  onOpenChange,
  projectId,
  selectedPaths,
  onAdd,
}: ContextFilesDialogProps) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<ipc.ProjectFileEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [retryVersion, setRetryVersion] = useState(0);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setSelected([]);
    setError(null);
    setResults([]);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    const timer = setTimeout(() => {
      void ipc
        .listProjectFiles(projectId, query)
        .then((entries) => {
          if (!cancelled) {
            setResults(entries);
            setError(null);
            setLoading(false);
          }
        })
        .catch((e) => {
          if (!cancelled) {
            setError(ipc.describeError(e));
            setLoading(false);
          }
        });
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [open, projectId, query, retryVersion]);

  const selectedSet = useMemo(() => new Set(selectedPaths), [selectedPaths]);

  function toggle(path: string) {
    setSelected((prev) => (prev.includes(path) ? prev.filter((p) => p !== path) : [...prev, path]));
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-lg gap-3">
        <DialogHeader>
          <DialogTitle>Add files to context</DialogTitle>
          <DialogDescription>
            Selected project files are included as context for your next message only. Files blocked
            by Secret protection cannot be sent.
          </DialogDescription>
        </DialogHeader>

        <Command shouldFilter={false} className="border-border rounded-md border">
          <CommandInput placeholder="Search project files…" value={query} onValueChange={setQuery} autoFocus />
          <CommandList className="max-h-72">
            {loading ? (
              <div className="text-muted-foreground flex items-center justify-center gap-2 py-8 text-sm"><Loader2 className="size-4 animate-spin" /> Searching project files…</div>
            ) : error ? (
              <div role="alert" className="space-y-2 px-4 py-6 text-center text-sm">
                <p className="text-destructive">{error}</p>
                <Button size="sm" variant="outline" onClick={() => setRetryVersion((value) => value + 1)}>Try again</Button>
              </div>
            ) : results.length === 0 ? (
              <CommandEmpty>No matching files</CommandEmpty>
            ) : (
              results.map((entry) => {
                const already = selectedSet.has(entry.path);
                const picked = selected.includes(entry.path);
                const disabled = entry.denylisted || already;
                return (
                  <CommandItem
                    key={entry.path}
                    value={entry.path}
                    disabled={disabled}
                    onSelect={() => {
                      if (!disabled) toggle(entry.path);
                    }}
                    className={cn(entry.denylisted && "opacity-50")}
                  >
                    <span
                      className={cn(
                        "border-border grid size-4 shrink-0 place-items-center rounded-sm border",
                        (picked || already) && "bg-primary border-primary text-primary-foreground",
                      )}
                      aria-hidden="true"
                    >
                      {(picked || already) && <Check className="size-3" strokeWidth={2} />}
                    </span>
                    <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{entry.path}</span>
                    {entry.denylisted ? (
                      <span className="text-muted-foreground shrink-0 text-[11px]">
                        protected — cannot be sent
                      </span>
                    ) : already ? (
                      <span className="text-muted-foreground shrink-0 text-[11px]">selected</span>
                    ) : null}
                  </CommandItem>
                );
              })
            )}
          </CommandList>
        </Command>

        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button
            size="sm"
            disabled={selected.length === 0}
            onClick={() => {
              onAdd(selected);
              onOpenChange(false);
            }}
          >
            <FileCode2 className="size-3.5" strokeWidth={1.5} />
            Add {selected.length > 0 ? selected.length : ""} to context
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

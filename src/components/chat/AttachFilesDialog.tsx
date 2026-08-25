import { useEffect, useMemo, useState } from "react";
import { Check, Paperclip } from "lucide-react";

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
 * The attachment picker (UX change U5): a searchable multi-select over the
 * project's files. Denylisted files are shown greyed and cannot be chosen —
 * section 15's rule holds for attachments exactly as it did for pins.
 */
interface AttachFilesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  projectId: number;
  /** Already attached — shown ticked and not offered again. */
  attached: string[];
  onAttach: (paths: string[]) => void;
}

export function AttachFilesDialog({
  open,
  onOpenChange,
  projectId,
  attached,
  onAttach,
}: AttachFilesDialogProps) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<ipc.ProjectFileEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string[]>([]);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setSelected([]);
    setError(null);
  }, [open]);

  useEffect(() => {
    if (!open) return;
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
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [open, projectId, query]);

  const attachedSet = useMemo(() => new Set(attached), [attached]);

  function toggle(path: string) {
    setSelected((prev) => (prev.includes(path) ? prev.filter((p) => p !== path) : [...prev, path]));
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-lg gap-3">
        <DialogHeader>
          <DialogTitle>Attach files</DialogTitle>
          <DialogDescription>
            Chosen files are sent with this message only. Files on the secret denylist cannot be
            attached.
          </DialogDescription>
        </DialogHeader>

        <Command shouldFilter={false} className="border-border rounded-md border">
          <CommandInput placeholder="Search project files…" value={query} onValueChange={setQuery} autoFocus />
          <CommandList className="max-h-72">
            {error ? (
              <CommandEmpty>{error}</CommandEmpty>
            ) : results.length === 0 ? (
              <CommandEmpty>No matching files</CommandEmpty>
            ) : (
              results.map((entry) => {
                const already = attachedSet.has(entry.path);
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
                      <span className="text-muted-foreground shrink-0 text-[11px]">attached</span>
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
              onAttach(selected);
              onOpenChange(false);
            }}
          >
            <Paperclip className="size-3.5" strokeWidth={1.5} />
            Attach {selected.length > 0 ? selected.length : ""}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

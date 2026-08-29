import { useCallback, useEffect, useState } from "react";
import { RefreshCw, ScrollText } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { LOG_PAGE_SIZE } from "@/lib/constants";
import * as ipc from "@/lib/ipc";

/** Section 20: never colour alone. The word is the signal. */
function levelVariant(level: string) {
  switch (level) {
    case "error":
      return "destructive" as const;
    case "warn":
      return "warning" as const;
    case "info":
      return "info" as const;
    default:
      return "default" as const;
  }
}

export function LogsTab() {
  const [level, setLevel] = useState<ipc.LogLevelFilter>("all");
  const [rows, setRows] = useState<ipc.LogRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async (next: ipc.LogLevelFilter) => {
    setBusy(true);
    try {
      setRows(await ipc.getLogs(next, LOG_PAGE_SIZE));
      setError(null);
    } catch (e) {
      setError(ipc.describeError(e));
    } finally {
      setBusy(false);
    }
  }, []);

  // Radix unmounts an inactive tab, so this runs when the tab is opened and
  // again whenever the filter changes — not once per app launch.
  useEffect(() => {
    void load(level);
  }, [level, load]);

  return (
    <div className="flex h-full flex-col">
      <div className="border-border flex shrink-0 items-center gap-2 border-b px-3 py-2">
        <Select
          value={level}
          onValueChange={(value) => setLevel(value as ipc.LogLevelFilter)}
        >
          <SelectTrigger aria-label="Filter by level" className="w-32">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">All levels</SelectItem>
            {ipc.LOG_LEVELS.map((value) => (
              <SelectItem key={value} value={value}>
                {value}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        <Button
          variant="ghost"
          size="sm"
          className="text-muted-foreground hover:text-foreground ml-auto h-7"
          disabled={busy}
          onClick={() => void load(level)}
        >
          <RefreshCw className="size-4" strokeWidth={1.5} />
          Refresh
        </Button>
      </div>

      <div className="min-h-0 flex-1">
        {error ? (
          <EmptyState
            icon={ScrollText}
            title="The activity log could not be read"
            description={error}
            action={
              <Button size="sm" variant="outline" onClick={() => void load(level)}>
                Try again
              </Button>
            }
          />
        ) : rows === null ? (
          <EmptyState icon={ScrollText} title="Loading…" />
        ) : rows.length === 0 ? (
          <EmptyState icon={ScrollText} title="No log entries" />
        ) : (
          <ScrollArea className="h-full">
            <ul className="divide-border divide-y">
              {rows.map((row) => (
                <li key={row.id} className="space-y-1 px-3 py-2">
                  <div className="flex items-center gap-2">
                    <Badge variant={levelVariant(row.level)}>{row.level}</Badge>
                    <span className="text-muted-foreground truncate font-mono text-[11px]">
                      {row.scope}
                    </span>
                    <span className="text-muted-foreground ml-auto shrink-0 font-mono text-[11px]">
                      {row.createdAt}
                    </span>
                  </div>
                  <p className="font-mono text-ui break-words">{row.message}</p>
                  {row.dataJson && (
                    <p className="text-muted-foreground font-mono text-[11px] break-all">
                      {row.dataJson}
                    </p>
                  )}
                </li>
              ))}
            </ul>
          </ScrollArea>
        )}
      </div>
    </div>
  );
}

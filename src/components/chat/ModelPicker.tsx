import { useEffect, useMemo, useState } from "react";
import { Check, Search, Sparkles } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import * as ipc from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * The models offered without asking the provider, so the menu is never empty
 * while the real list is still loading — or when it cannot be fetched at all.
 * Mirrors the settings window's own list.
 */
const RECOMMENDED: Record<ipc.ProviderId, string[]> = {
  openai: ["gpt-5.6", "gpt-5.4"],
  anthropic: ["claude-sonnet-5", "claude-opus-5", "claude-haiku-4-5"],
};

/**
 * Switch the model from the composer.
 *
 * Choosing a model is part of asking for a change — a small edit and an
 * architectural one do not want the same model — and making that a trip to a
 * settings window meant it rarely happened. This writes the same setting the
 * settings window does, so the two never disagree.
 */
export function ModelPicker({ disabled }: { disabled?: boolean }) {
  const settings = useAppStore((s) => s.settings);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const keyStored = useAppStore((s) => s.keyStored);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);

  const [fetched, setFetched] = useState<string[] | null>(null);
  const [saving, setSaving] = useState(false);
  /** What the user has typed to narrow the list. Display only. */
  const [query, setQuery] = useState("");

  const provider = settings?.provider ?? "openai";
  const model = settings?.model ?? "";

  // The provider's own list, once a key exists. A failure is silent: the
  // recommended names below still give the menu something to offer.
  useEffect(() => {
    if (!keyStored || !settings?.providerBaseUrl) return;
    let live = true;
    void ipc
      .listModels(provider, settings.providerBaseUrl)
      .then((models) => live && setFetched(models))
      .catch(() => live && setFetched(null));
    return () => {
      live = false;
    };
  }, [provider, settings?.providerBaseUrl, keyStored]);

  const choices = [...new Set([...RECOMMENDED[provider], ...(fetched ?? []), model])]
    .filter(Boolean)
    .sort();

  // Filtering only — the list, its order, and what selecting one does are
  // unchanged. A provider can return a long list, and finding a name in it
  // meant scrolling.
  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return choices;
    return choices.filter((name) => name.toLowerCase().includes(needle));
  }, [choices, query]);

  async function choose(next: string) {
    if (!settings || next === settings.model) return;
    setSaving(true);
    try {
      await saveSettings({ ...settings, model: next });
    } finally {
      setSaving(false);
    }
  }

  if (!settings) return null;

  return (
    // The query is cleared whenever the menu opens or closes, so reopening
    // never starts with a filter left over from last time hiding models.
    <DropdownMenu onOpenChange={() => setQuery("")}>
      <DropdownMenuTrigger asChild>
        <Button
          size="sm"
          variant="ghost"
          disabled={disabled || saving}
          className="text-muted-foreground hover:text-foreground h-7 max-w-44 gap-1.5 px-2"
          aria-label={`Model: ${model || "not set"}`}
        >
          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.5} />
          <span className="truncate font-mono text-[11px]">{model || "Model"}</span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="scrollbar-visible max-h-80 w-56 overflow-y-auto">
        <DropdownMenuLabel>Model</DropdownMenuLabel>
        {/* Typing here narrows the list below. `onKeyDown` stops the menu's
            own type-ahead from stealing the keystrokes and moving the
            highlight instead of filling the field; Escape still closes the
            menu, which is why it is left to propagate. */}
        <div className="px-1 py-1">
          <div className="relative">
            <Search
              className="text-muted-foreground pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2"
              strokeWidth={1.5}
            />
            <input
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key !== "Escape") event.stopPropagation();
              }}
              placeholder="Search models…"
              aria-label="Search models"
              className="border-input bg-background placeholder:text-muted-foreground focus-visible:ring-ring/50 h-7 w-full rounded-md border pl-7 pr-2 text-xs outline-none focus-visible:ring-[3px]"
            />
          </div>
        </div>
        {shown.length === 0 && (
          <p className="text-muted-foreground px-2 py-1.5 text-xs">No model matches that name.</p>
        )}
        {shown.map((name) => (
          <DropdownMenuItem key={name} onSelect={() => void choose(name)}>
            <span className="min-w-0 flex-1 truncate font-mono text-xs">{name}</span>
            {name === model && <Check className="text-primary size-3.5 shrink-0" strokeWidth={1.5} />}
          </DropdownMenuItem>
        ))}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => openAppSettings("provider")}>
          Provider settings…
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

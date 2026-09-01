import { useEffect, useState } from "react";
import { Check, Sparkles } from "lucide-react";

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
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          size="sm"
          variant="ghost"
          disabled={disabled || saving}
          className="text-muted-foreground hover:text-foreground h-7 max-w-44 gap-1.5 px-2"
          aria-label={`Model: ${model || "not set"}`}
          title={model || "Choose a model"}
        >
          <Sparkles className="size-3.5 shrink-0" strokeWidth={1.5} />
          <span className="truncate font-mono text-[11px]">{model || "Model"}</span>
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="scrollbar-visible max-h-80 w-56 overflow-y-auto">
        <DropdownMenuLabel>Model</DropdownMenuLabel>
        {choices.map((name) => (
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

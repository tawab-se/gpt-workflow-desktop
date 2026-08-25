import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import * as ipc from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";

/**
 * Settings (AGENTS.md section 20).
 *
 * Phase 0 ships the Provider tab. The tab bar is structural so the Limits tab
 * (PLAN decision 12) and Appearance drop in at Phase 7 without a rewrite.
 */
type SettingsTab = "provider";

interface SettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function SettingsDialog({ open, onOpenChange }: SettingsDialogProps) {
  const settings = useAppStore((s) => s.settings);
  const appInfo = useAppStore((s) => s.appInfo);
  const launchCount = useAppStore((s) => s.launchCount);
  const keyStored = useAppStore((s) => s.keyStored);
  const error = useAppStore((s) => s.error);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const saveApiKey = useAppStore((s) => s.saveApiKey);
  const clearApiKey = useAppStore((s) => s.clearApiKey);

  const [tab] = useState<SettingsTab>("provider");
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);

  // §16: the model is user-selected from a fetched list where possible, with
  // free-text entry as a fallback — `modelsError` set means the fetch failed
  // and the plain Input below takes over, showing the provider's own message.
  const [availableModels, setAvailableModels] = useState<string[] | null>(null);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [loadingModels, setLoadingModels] = useState(false);

  // Re-seed the form whenever the dialog opens, so a cancelled edit does not
  // linger into the next visit.
  useEffect(() => {
    if (open && settings) {
      setBaseUrl(settings.providerBaseUrl);
      setModel(settings.model);
      setApiKeyInput("");
      setStatus("");
      setAvailableModels(null);
      setModelsError(null);
    }
  }, [open, settings]);

  async function refreshModels(url: string) {
    if (!url.trim()) return;
    setLoadingModels(true);
    setModelsError(null);
    try {
      const models = await ipc.listModels(url.trim());
      setAvailableModels(models);
    } catch (e) {
      setAvailableModels(null);
      setModelsError(ipc.describeError(e));
    } finally {
      setLoadingModels(false);
    }
  }

  // Fetched once the dialog opens with a stored base URL and a key already
  // present — no point calling `/models` before there is a key to send.
  useEffect(() => {
    if (open && settings?.providerBaseUrl && keyStored) {
      void refreshModels(settings.providerBaseUrl);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, keyStored]);

  async function handleSaveProvider() {
    if (!settings) return;
    setBusy(true);
    // The whole struct goes back, with the `ui` group carried through
    // untouched — this dialog edits the provider half and nothing else.
    const ok = await saveSettings({ ...settings, providerBaseUrl: baseUrl, model });
    setStatus(ok ? "Provider settings saved." : "");
    setBusy(false);
    if (ok) void refreshModels(baseUrl);
  }

  async function handleSaveKey() {
    if (!apiKeyInput.trim()) return;
    setBusy(true);
    const ok = await saveApiKey(apiKeyInput.trim());
    // Cleared from component state immediately either way. The value is not
    // kept in the store and never comes back from the backend.
    setApiKeyInput("");
    setStatus(ok ? "API key stored in the OS credential store." : "");
    setBusy(false);
  }

  async function handleClearKey() {
    setBusy(true);
    const ok = await clearApiKey();
    setStatus(ok ? "API key cleared." : "");
    setBusy(false);
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-xl">
        <DialogHeader>
          <DialogTitle>Settings</DialogTitle>
          <DialogDescription>
            Your API key is stored in the operating system credential store, never
            in DevLoop&apos;s database.
          </DialogDescription>
        </DialogHeader>

        <div className="border-border flex gap-1 border-b">
          <button
            type="button"
            aria-current={tab === "provider" ? "page" : undefined}
            className="border-primary text-foreground border-b-2 px-3 py-2 text-sm"
          >
            Provider
          </button>
        </div>

        <div className="space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="provider-base-url">Base URL</Label>
            <Input
              id="provider-base-url"
              value={baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
              placeholder="https://api.openai.com/v1"
            />
            <p className="text-muted-foreground text-xs">
              Any OpenAI-compatible endpoint works here — Azure OpenAI, OpenRouter,
              or a local server.
            </p>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="provider-model">Model</Label>
            {availableModels && availableModels.length > 0 ? (
              <Select value={model} onValueChange={setModel}>
                <SelectTrigger id="provider-model" className="w-full">
                  <SelectValue placeholder="Choose a model" />
                </SelectTrigger>
                <SelectContent>
                  {availableModels.map((m) => (
                    <SelectItem key={m} value={m}>
                      {m}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : (
              <Input
                id="provider-model"
                value={model}
                onChange={(e) => setModel(e.target.value)}
                placeholder="e.g. gpt-5"
              />
            )}
            <p className="text-muted-foreground text-xs">
              {loadingModels
                ? "Fetching the model list…"
                : modelsError
                  ? `Could not fetch the model list: ${modelsError}. Enter a model name directly.`
                  : "Fetched from the provider once a key is stored. Falls back to free text if the list can't be fetched."}
            </p>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="api-key">API key</Label>
            <p className="text-sm">
              Status:{" "}
              <span data-testid="key-status">
                {keyStored === null
                  ? "checking…"
                  : keyStored
                    ? "key stored"
                    : "no key stored"}
              </span>
            </p>
            <Input
              id="api-key"
              type="password"
              value={apiKeyInput}
              onChange={(e) => setApiKeyInput(e.target.value)}
              placeholder="sk-…"
            />
          </div>

          {error && (
            <p role="alert" className="text-destructive text-sm">
              {error}
            </p>
          )}
          {status && !error && (
            <p role="status" className="text-muted-foreground text-sm">
              {status}
            </p>
          )}

          <div className="flex flex-wrap gap-2">
            <Button onClick={handleSaveProvider} disabled={busy}>
              Save provider
            </Button>
            <Button variant="secondary" onClick={handleSaveKey} disabled={busy}>
              Save key
            </Button>
            <Button variant="outline" onClick={handleClearKey} disabled={busy}>
              Clear key
            </Button>
          </div>

          {/* Phase 0's foundation check, kept reachable. Every line here is a
              live IPC round-trip, so a broken bridge shows as a dash rather
              than as a mystery. */}
          <div className="border-border space-y-1 border-t pt-3">
            <p className="text-muted-foreground text-[11px] tracking-wide uppercase">
              About
            </p>
            <p className="text-muted-foreground font-mono text-xs">
              {appInfo ? `${appInfo.name} ${appInfo.version}` : "—"}
              {" · tauri "}
              {appInfo?.tauriVersion ?? "—"}
              {" · "}
              {launchCount === null ? "—" : `${launchCount} launches`}
            </p>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}

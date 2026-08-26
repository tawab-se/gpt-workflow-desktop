import { useEffect, useState } from "react";
import { ChevronRight, Info, KeyRound, RefreshCw, RotateCcw, SlidersHorizontal } from "lucide-react";

import { SettingsGroup, SettingsShell, type ShellSection } from "@/components/settings/SettingsShell";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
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
import { Switch } from "@/components/ui/switch";
import * as constants from "@/lib/constants";
import * as ipc from "@/lib/ipc";
import type { GuardSettings, ProviderId } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAppStore } from "@/store/useAppStore";
import { useLayoutStore, type AppSettingsSection } from "@/store/useLayoutStore";

/**
 * App Settings (AGENTS.md section 20; UX change U1): Provider, Limits
 * (tiered per decision D12 — Basic and Advanced; every value is enforced in
 * the Runner regardless of tier), and About. Opened by Ctrl+, and the rail's
 * gear; reads its section from the layout store.
 */

const SECTIONS: ShellSection<AppSettingsSection>[] = [
  { key: "provider", label: "AI Provider", icon: KeyRound, hint: "Provider, key, and model" },
  { key: "limits", label: "Safety & budgets", icon: SlidersHorizontal, hint: "Spend and repair limits" },
  { key: "about", label: "About", icon: Info, hint: "Version and diagnostics" },
];

const OPENAI_BASE_URL = "https://api.openai.com/v1";
const ANTHROPIC_BASE_URL = "https://api.anthropic.com/v1";
const RECOMMENDED_MODELS: Record<ProviderId, string[]> = {
  openai: ["gpt-5.6", "gpt-5.4"],
  anthropic: ["claude-sonnet-5", "claude-opus-5", "claude-haiku-4-5"],
  custom: [],
};

function modelChoices(provider: ProviderId, fetched: string[] | null, selected: string): string[] {
  return [...new Set([...RECOMMENDED_MODELS[provider], ...(fetched ?? []), selected].filter(Boolean))].sort();
}

/** Defaults per field — the section 14 table, mirrored in `constants.ts`. */
const GUARD_DEFAULTS: GuardSettings = {
  maxRepairAttempts: constants.MAX_REPAIR_ATTEMPTS,
  confirmEachRepair: false,
  stopOnRepeatedError: true,
  runBudgetUsd: constants.RUN_BUDGET_USD,
  dailyBudgetUsd: constants.DAILY_BUDGET_USD,
  buildTimeoutSeconds: constants.BUILD_TIMEOUT_SECONDS,
  startTimeoutSeconds: constants.START_TIMEOUT_SECONDS,
  testTimeoutSeconds: constants.TEST_TIMEOUT_SECONDS,
  readinessTimeoutSeconds: constants.READINESS_TIMEOUT_SECONDS,
  maxExcerptChars: constants.MAX_EXCERPT_CHARS,
  maxContextFiles: constants.MAX_CONTEXT_FILES,
  maxContextTokens: constants.MAX_CONTEXT_TOKENS,
  maxMapTokens: constants.MAX_MAP_TOKENS,
  maxSearchResults: constants.MAX_SEARCH_RESULTS,
  discoveryTimeoutSeconds: constants.DISCOVERY_TIMEOUT_SECONDS,
  logRetentionDays: constants.LOG_RETENTION_DAYS,
  maxAgentRounds: constants.MAX_AGENT_ROUNDS,
  maxLocalToolCalls: constants.MAX_LOCAL_TOOL_CALLS,
  maxWebSearchCalls: constants.MAX_WEB_SEARCH_CALLS,
  maxAgentToolTokens: constants.MAX_AGENT_TOOL_TOKENS,
  maxFilesPerToolCall: constants.MAX_FILES_PER_TOOL_CALL,
};

type NumericGuard = Exclude<keyof GuardSettings, "confirmEachRepair" | "stopOnRepeatedError">;

interface NumericField {
  key: NumericGuard;
  label: string;
  hint: string;
  min: number;
  max: number;
  step?: number;
  unit?: string;
}

const BASIC_NUMERIC: NumericField[] = [
  {
    key: "maxRepairAttempts",
    label: "Maximum repair rounds",
    hint: "0 means apply and run the pipeline, never repair.",
    min: 0,
    max: 20,
  },
  {
    key: "runBudgetUsd",
    label: "Run budget",
    hint: "A run stops before the call that would pass this.",
    min: 0,
    max: 1000,
    step: 0.01,
    unit: "USD",
  },
  {
    key: "dailyBudgetUsd",
    label: "Daily budget",
    hint: "New runs and messages are refused past this; a warning appears at 80 %.",
    min: 0,
    max: 10_000,
    step: 0.01,
    unit: "USD",
  },
];

const ADVANCED_NUMERIC: NumericField[] = [
  { key: "buildTimeoutSeconds", label: "Build timeout", hint: "", min: 5, max: 7200, unit: "s" },
  { key: "startTimeoutSeconds", label: "Start timeout", hint: "", min: 5, max: 7200, unit: "s" },
  { key: "testTimeoutSeconds", label: "Test timeout", hint: "", min: 5, max: 7200, unit: "s" },
  {
    key: "readinessTimeoutSeconds",
    label: "Readiness timeout",
    hint: "How long the start stage waits for the app URL to answer.",
    min: 5,
    max: 7200,
    unit: "s",
  },
  {
    key: "maxExcerptChars",
    label: "Output excerpt ceiling",
    hint: "The most build/test output sent to the model per repair.",
    min: 1000,
    max: 100_000,
    unit: "chars",
  },
  { key: "maxContextFiles", label: "Maximum context files", hint: "", min: 1, max: 200 },
  {
    key: "maxContextTokens",
    label: "Maximum context tokens",
    hint: "The largest lever on spend — a rising number is a defect to investigate.",
    min: 1000,
    max: 200_000,
  },
  { key: "maxMapTokens", label: "Symbol map tokens", hint: "0 disables the outline.", min: 0, max: 20_000 },
  { key: "maxSearchResults", label: "Maximum search results", hint: "", min: 1, max: 200 },
  {
    key: "discoveryTimeoutSeconds",
    label: "Discovery timeout",
    hint: "The engine is killed past this; selected context only.",
    min: 1,
    max: 120,
    unit: "s",
  },
  {
    key: "logRetentionDays",
    label: "Log retention",
    hint: "Older activity-log rows are pruned at startup.",
    min: 0,
    max: 3650,
    unit: "days",
  },
  { key: "maxAgentRounds", label: "Maximum agent rounds", hint: "Provider rounds in one message or repair.", min: 1, max: 20 },
  { key: "maxLocalToolCalls", label: "Maximum local tool calls", hint: "Combined project searches and reads.", min: 1, max: 50 },
  { key: "maxWebSearchCalls", label: "Maximum web searches", hint: "Hosted searches per turn.", min: 0, max: 20 },
  { key: "maxAgentToolTokens", label: "Agent tool-output tokens", hint: "Cumulative local retrieval output.", min: 1000, max: 100_000 },
  { key: "maxFilesPerToolCall", label: "Files per read call", hint: "Maximum files in one read batch.", min: 1, max: 10 },
];

export function AppSettingsWindow() {
  const section = useLayoutStore((s) => s.appSettings);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const closeAppSettings = useLayoutStore((s) => s.closeAppSettings);

  const settings = useAppStore((s) => s.settings);
  const appInfo = useAppStore((s) => s.appInfo);
  const launchCount = useAppStore((s) => s.launchCount);
  const keyStored = useAppStore((s) => s.keyStored);
  const error = useAppStore((s) => s.error);
  const saveSettings = useAppStore((s) => s.saveSettings);
  const saveApiKey = useAppStore((s) => s.saveApiKey);
  const clearApiKey = useAppStore((s) => s.clearApiKey);
  const refreshKeyStatus = useAppStore((s) => s.refreshKeyStatus);

  const open = section !== null;
  const active: AppSettingsSection = section ?? "provider";

  const [baseUrl, setBaseUrl] = useState("");
  const [providerPreset, setProviderPreset] = useState<ProviderId>("openai");
  const [model, setModel] = useState("");
  const [providerTransport, setProviderTransport] = useState<"auto" | "responses" | "chat_completions">("auto");
  const [agenticRetrievalEnabled, setAgenticRetrievalEnabled] = useState(true);
  const [webSearchEnabled, setWebSearchEnabled] = useState(false);
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const [guards, setGuards] = useState<GuardSettings>(GUARD_DEFAULTS);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [providerAdvancedOpen, setProviderAdvancedOpen] = useState(false);
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const [availableModels, setAvailableModels] = useState<string[] | null>(null);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [loadingModels, setLoadingModels] = useState(false);
  const [clearKeyOpen, setClearKeyOpen] = useState(false);

  // Re-seed whenever the window opens, so a cancelled edit never lingers.
  useEffect(() => {
    if (open && settings) {
      setBaseUrl(settings.providerBaseUrl);
      setProviderPreset(settings.provider);
      setModel(settings.model);
      setProviderTransport(settings.providerTransport);
      setAgenticRetrievalEnabled(settings.agenticRetrievalEnabled);
      setWebSearchEnabled(settings.webSearchEnabled);
      setGuards(settings.guards);
      setApiKeyInput("");
      setStatus("");
      setAvailableModels(null);
      setModelsError(null);
      setAdvancedOpen(false);
      setProviderAdvancedOpen(false);
      setDiagnosticsOpen(false);
    }
  }, [open, settings]);

  async function refreshModels(provider: ProviderId, url: string) {
    if (!url.trim()) return;
    setLoadingModels(true);
    setModelsError(null);
    try {
      setAvailableModels(await ipc.listModels(provider, url.trim()));
    } catch (e) {
      setAvailableModels(null);
      setModelsError(ipc.describeError(e));
    } finally {
      setLoadingModels(false);
    }
  }

  // §16: the list is fetched once a key is stored — no point before.
  useEffect(() => {
    if (open && baseUrl && keyStored) void refreshModels(providerPreset, baseUrl);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, keyStored]);

  function handleProviderPreset(next: ProviderId) {
    setProviderPreset(next);
    setAvailableModels(null);
    setModelsError(null);
    const nextBaseUrl = next === "openai"
      ? OPENAI_BASE_URL
      : next === "anthropic"
        ? ANTHROPIC_BASE_URL
        : "";
    setBaseUrl(nextBaseUrl);
    if (next === "openai") {
      setProviderTransport("responses");
      setModel(RECOMMENDED_MODELS.openai[0]);
    } else if (next === "anthropic") {
      setProviderTransport("auto");
      setModel(RECOMMENDED_MODELS.anthropic[0]);
    } else {
      setProviderTransport("auto");
      setModel("");
      setProviderAdvancedOpen(true);
    }
    void refreshKeyStatus(next).then((stored) => {
      if (stored && nextBaseUrl) void refreshModels(next, nextBaseUrl);
    });
  }

  async function handleSaveProvider() {
    if (!settings) return;
    if (providerProblem) return;
    setBusy(true);
    const savingKey = apiKeyInput.trim().length > 0;
    const ok = await saveSettings({ ...settings, provider: providerPreset, providerBaseUrl: baseUrl, model, providerTransport, agenticRetrievalEnabled, webSearchEnabled });
    if (!ok) {
      setStatus("");
      setBusy(false);
      return;
    }
    if (savingKey) {
      const keyOk = await saveApiKey(providerPreset, apiKeyInput.trim());
      if (!keyOk) {
        setStatus("Provider saved, but the API key could not be stored.");
        setBusy(false);
        return;
      }
      setApiKeyInput("");
    }
    setStatus(savingKey ? "Provider and API key saved." : "Provider saved.");
    setBusy(false);
    void refreshModels(providerPreset, baseUrl);
  }

  async function handleConnectCustom() {
    if (providerPreset !== "custom" || !baseUrl.trim() || !apiKeyInput.trim()) return;
    setBusy(true);
    const keyOk = await saveApiKey(providerPreset, apiKeyInput.trim());
    if (keyOk) {
      setApiKeyInput("");
      await refreshModels(providerPreset, baseUrl);
      setStatus("Custom key saved and models loaded.");
    }
    setBusy(false);
  }

  async function handleClearKey() {
    setBusy(true);
    const ok = await clearApiKey(providerPreset);
    setStatus(ok ? "API key cleared." : "");
    setBusy(false);
  }

  const limitsProblem = validateGuards(guards);
  const providerProblem = !baseUrl.trim()
    ? "Choose a provider endpoint."
    : !/^https?:\/\//i.test(baseUrl.trim())
      ? "Base URL must start with http:// or https://."
      : !model.trim()
        ? "Choose a model."
        : null;
  const providerDirty = Boolean(settings && (
    providerPreset !== settings.provider ||
    baseUrl !== settings.providerBaseUrl ||
    model !== settings.model ||
    providerTransport !== settings.providerTransport ||
    agenticRetrievalEnabled !== settings.agenticRetrievalEnabled ||
    webSearchEnabled !== settings.webSearchEnabled ||
    apiKeyInput.trim()
  ));
  const limitsDirty = Boolean(settings && JSON.stringify(guards) !== JSON.stringify(settings.guards));
  const activeDirty = active === "provider" ? providerDirty : active === "limits" ? limitsDirty : false;

  function discardActive() {
    if (!settings) return;
    if (active === "provider") {
      setBaseUrl(settings.providerBaseUrl);
      setProviderPreset(settings.provider);
      setModel(settings.model);
      setProviderTransport(settings.providerTransport);
      setAgenticRetrievalEnabled(settings.agenticRetrievalEnabled);
      setWebSearchEnabled(settings.webSearchEnabled);
      setApiKeyInput("");
    } else if (active === "limits") {
      setGuards(settings.guards);
    }
    setStatus("");
  }

  function canLeave(): boolean {
    if (!activeDirty) return true;
    if (!window.confirm("Discard unsaved changes to App settings?")) return false;
    discardActive();
    return true;
  }

  async function handleSaveLimits() {
    if (!settings || limitsProblem) return;
    setBusy(true);
    const ok = await saveSettings({ ...settings, guards });
    setStatus(ok ? "Limits saved. They apply to the next run or message." : "");
    setBusy(false);
  }

  const note = error ? (
    <span role="alert" className="text-destructive">
      {error}
    </span>
  ) : limitsProblem && active === "limits" ? (
    <span role="alert" className="text-destructive">
      {limitsProblem}
    </span>
  ) : providerProblem && active === "provider" ? (
    <span role="alert" className="text-destructive">{providerProblem}</span>
  ) : status ? (
    <span role="status">{status}</span>
  ) : activeDirty ? (
    <span>Unsaved changes.</span>
  ) : null;

  const footer =
    active === "provider" ? (
      <>
        <Button variant="outline" size="sm" onClick={() => setClearKeyOpen(true)} disabled={busy || !keyStored}>
          Clear API key
        </Button>
        <Button variant="ghost" size="sm" onClick={discardActive} disabled={busy || !providerDirty}>Discard</Button>
        <Button size="sm" onClick={handleSaveProvider} disabled={busy || !providerDirty || providerProblem !== null}>
          Save
        </Button>
      </>
    ) : active === "limits" ? (
      <>
        <Button variant="outline" size="sm" onClick={() => setGuards(GUARD_DEFAULTS)} disabled={busy}>
          <RotateCcw className="size-3.5" strokeWidth={1.5} />
          Reset all
        </Button>
        <Button variant="ghost" size="sm" onClick={discardActive} disabled={busy || !limitsDirty}>Discard</Button>
        <Button size="sm" onClick={handleSaveLimits} disabled={busy || !limitsDirty || limitsProblem !== null}>
          Save limits
        </Button>
      </>
    ) : undefined;

  return (
    <>
    <SettingsShell
      open={open}
      onOpenChange={(next) => {
        if (!next && canLeave()) closeAppSettings();
      }}
      title="Settings"
      subtitle={appInfo ? `${appInfo.name} ${appInfo.version}` : undefined}
      sections={SECTIONS}
      active={active}
      onSelect={(key) => {
        if (key === active || canLeave()) openAppSettings(key);
      }}
      footer={footer}
      footerNote={note}
    >
      {active === "provider" && (
        <>
          <SettingsGroup
            title="AI provider"
            description="Choose where DevLoop sends model requests."
          >
            <div className="space-y-1.5">
              <Label htmlFor="provider-preset">Provider</Label>
              <Select value={providerPreset} onValueChange={(value) => handleProviderPreset(value as ProviderId)}>
                <SelectTrigger id="provider-preset"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="openai">OpenAI</SelectItem>
                  <SelectItem value="anthropic">Anthropic</SelectItem>
                  <SelectItem value="custom">Custom</SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="provider-model">Model</Label>
              <Select
                value={model}
                onValueChange={setModel}
                disabled={loadingModels || modelChoices(providerPreset, availableModels, model).length === 0}
              >
                <SelectTrigger id="provider-model" className="w-full" aria-invalid={!model.trim()}>
                  <SelectValue placeholder={loadingModels ? "Loading models…" : "Choose a model"} />
                </SelectTrigger>
                <SelectContent>
                  {modelChoices(providerPreset, availableModels, model).map((available) => (
                    <SelectItem key={available} value={available}>{available}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <div className="flex items-start justify-between gap-3">
                <p className="text-muted-foreground text-xs">
                  {loadingModels
                    ? "Fetching the model list…"
                    : modelsError
                      ? `Could not fetch the model list: ${modelsError}`
                      : providerPreset === "custom" && !availableModels
                        ? "Save a key and load models from this endpoint."
                        : "Choose a model available from this provider."}
                </p>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-6 shrink-0"
                  disabled={loadingModels || !keyStored || !baseUrl.trim()}
                  onClick={() => void refreshModels(providerPreset, baseUrl)}
                >
                  <RefreshCw className="size-3" /> Refresh
                </Button>
              </div>
            </div>
            <ToggleRow
              id="web-search"
              label="Web search"
              hint="Allows the provider to search the public web and may add cost."
              checked={webSearchEnabled}
              defaultValue={false}
              onChange={setWebSearchEnabled}
            />
          </SettingsGroup>

          <SettingsGroup
            title="API key"
            description="Stored securely by the operating system and never shown again."
          >
            <div className="space-y-1.5">
              <Label htmlFor="api-key">{keyStored ? "Replace key" : "Key"}</Label>
              <Input
                id="api-key"
                type="password"
                value={apiKeyInput}
                onChange={(e) => setApiKeyInput(e.target.value)}
                placeholder={providerPreset === "anthropic" ? "sk-ant-…" : providerPreset === "openai" ? "sk-…" : "Provider API key"}
                autoComplete="off"
              />
              <p data-testid="key-status" className="text-muted-foreground text-xs">
                {keyStored === null ? "Checking secure storage…" : keyStored ? "A key is stored securely." : "No key is stored yet."}
              </p>
              {providerPreset === "custom" && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={busy || !baseUrl.trim() || !apiKeyInput.trim()}
                  onClick={() => void handleConnectCustom()}
                >
                  Save key and load models
                </Button>
              )}
            </div>
          </SettingsGroup>

          <Disclosure
            open={providerAdvancedOpen}
            onToggle={() => setProviderAdvancedOpen((value) => !value)}
            label="Advanced provider options"
            description="Custom endpoint compatibility and project retrieval behavior."
          />
          {providerAdvancedOpen && (
            <SettingsGroup title="Advanced provider options">
              <div className="space-y-1.5">
                <Label htmlFor="provider-base-url">Base URL</Label>
                <Input
                  id="provider-base-url"
                  aria-invalid={Boolean(baseUrl.trim() && !/^https?:\/\//i.test(baseUrl.trim()))}
                  value={baseUrl}
                  onChange={(event) => setBaseUrl(event.target.value)}
                  disabled={providerPreset !== "custom"}
                  placeholder={OPENAI_BASE_URL}
                />
                {providerPreset !== "custom" && (
                  <p className="text-muted-foreground text-xs">Managed automatically for {providerPreset === "openai" ? "OpenAI" : "Anthropic"}.</p>
                )}
                {providerProblem && providerPreset === "custom" && (
                  <p role="alert" className="text-destructive text-xs">{providerProblem}</p>
                )}
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="provider-transport">API compatibility</Label>
                <Select
                  value={providerTransport}
                  onValueChange={(value) => setProviderTransport(value as typeof providerTransport)}
                  disabled={providerPreset !== "custom"}
                >
                  <SelectTrigger id="provider-transport"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    <SelectItem value="auto">Automatic</SelectItem>
                    <SelectItem value="responses">Responses API</SelectItem>
                    <SelectItem value="chat_completions">Chat Completions</SelectItem>
                  </SelectContent>
                </Select>
              </div>
              <ToggleRow
                id="agentic-retrieval"
                label="Let the agent find project files"
                hint="Allows bounded, read-only project search and file reads."
                checked={agenticRetrievalEnabled}
                defaultValue={true}
                onChange={setAgenticRetrievalEnabled}
              />
            </SettingsGroup>
          )}
        </>
      )}

      {active === "limits" && (
        <>
          <p className="text-muted-foreground text-xs">
            These limits keep automated repairs predictable and spending under your control.
          </p>
          <SettingsGroup title="Spending" description="DevLoop stops before exceeding either limit.">
            {BASIC_NUMERIC.filter((field) => field.key !== "maxRepairAttempts").map((field) => (
              <NumericRow
                key={field.key}
                field={field}
                value={guards[field.key]}
                onChange={(v) => setGuards({ ...guards, [field.key]: v })}
              />
            ))}
          </SettingsGroup>
          <SettingsGroup title="Repairs" description="Control how many automatic fixes a failed run may try.">
            {BASIC_NUMERIC.filter((field) => field.key === "maxRepairAttempts").map((field) => (
              <NumericRow
                key={field.key}
                field={field}
                value={guards[field.key]}
                onChange={(v) => setGuards({ ...guards, [field.key]: v })}
              />
            ))}
            <ToggleRow
              id="confirm-each-repair"
              label="Confirm each repair attempt"
              hint="When on, every repair proposal waits for your Apply instead of continuing automatically."
              checked={guards.confirmEachRepair}
              defaultValue={GUARD_DEFAULTS.confirmEachRepair}
              onChange={(v) => setGuards({ ...guards, confirmEachRepair: v })}
            />
            <ToggleRow
              id="stop-on-repeated-error"
              label="Stop on repeated error"
              hint="Ends a run when a repair reproduces the same failure, rather than spending another attempt."
              checked={guards.stopOnRepeatedError}
              defaultValue={GUARD_DEFAULTS.stopOnRepeatedError}
              onChange={(v) => setGuards({ ...guards, stopOnRepeatedError: v })}
            />
          </SettingsGroup>

          <Disclosure
            open={advancedOpen}
            onToggle={() => setAdvancedOpen((value) => !value)}
            label="Advanced safeguards"
            description="Timeouts, context, retrieval, and log retention."
          />

          {advancedOpen && (
            <SettingsGroup title="Advanced safeguards">
              {ADVANCED_NUMERIC.map((field) => (
                <NumericRow
                  key={field.key}
                  field={field}
                  value={guards[field.key]}
                  onChange={(v) => setGuards({ ...guards, [field.key]: v })}
                />
              ))}
            </SettingsGroup>
          )}
        </>
      )}

      {active === "about" && (
        <>
          <SettingsGroup title="DevLoop">
            <dl className="grid grid-cols-[10rem_1fr] gap-y-1.5 text-ui">
              <dt className="text-muted-foreground">Version</dt>
              <dd className="font-mono text-[12px]">
                {appInfo ? `${appInfo.name} ${appInfo.version}` : "—"}
              </dd>
            </dl>
          </SettingsGroup>
          <Disclosure
            open={diagnosticsOpen}
            onToggle={() => setDiagnosticsOpen((value) => !value)}
            label="Diagnostics"
            description="Technical details useful when troubleshooting."
          />
          {diagnosticsOpen && (
            <>
              <SettingsGroup title="Diagnostics">
                <dl className="grid grid-cols-[10rem_1fr] gap-y-1.5 text-ui">
                  <dt className="text-muted-foreground">Tauri</dt>
                  <dd className="font-mono text-[12px]">{appInfo?.tauriVersion ?? "—"}</dd>
                  <dt className="text-muted-foreground">Launches</dt>
                  <dd className="font-mono text-[12px]">{launchCount ?? "—"}</dd>
                </dl>
              </SettingsGroup>
              <SettingsGroup
                title="Data"
                description="Database, rolling logs, checkpoint snapshots, and run output. The API key is stored separately by the operating system."
              >
                <p className="font-mono text-[12px] break-all">{appInfo?.dataDir ?? "—"}</p>
              </SettingsGroup>
              <SettingsGroup title="Model prices" description="Pricing data is refreshed independently of the app.">
                <p className="text-ui">
                  {appInfo ? `${appInfo.priceTableModels.toLocaleString()} priced models` : "—"}
                </p>
                <p className="text-muted-foreground font-mono text-[11px] break-all">
                  {appInfo?.priceTableSource ?? ""}
                </p>
              </SettingsGroup>
            </>
          )}
        </>
      )}
    </SettingsShell>
    <Dialog open={clearKeyOpen} onOpenChange={(next) => !busy && setClearKeyOpen(next)}>
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>Clear the stored API key?</DialogTitle>
          <DialogDescription>Chat will stop working until you save another key.</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => setClearKeyOpen(false)}>Cancel</Button>
          <Button variant="destructive" size="sm" disabled={busy} onClick={async () => { await handleClearKey(); setClearKeyOpen(false); }}>
            {busy ? "Clearing…" : "Clear API key"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
    </>
  );
}

function Disclosure({
  open,
  onToggle,
  label,
  description,
}: {
  open: boolean;
  onToggle: () => void;
  label: string;
  description: string;
}) {
  return (
    <button
      type="button"
      onClick={onToggle}
      className="hover:bg-muted/40 flex w-full items-center gap-2 rounded-md px-2 py-2 text-left transition-colors"
      aria-expanded={open}
    >
      <ChevronRight
        className={cn("text-muted-foreground size-3.5 shrink-0 transition-transform", open && "rotate-90")}
        strokeWidth={1.5}
      />
      <span className="min-w-0">
        <span className="block text-ui font-medium">{label}</span>
        <span className="text-muted-foreground block text-xs">{description}</span>
      </span>
    </button>
  );
}

function NumericRow({
  field,
  value,
  onChange,
}: {
  field: NumericField;
  value: number;
  onChange: (value: number) => void;
}) {
  const defaultValue = GUARD_DEFAULTS[field.key];
  const isDefault = value === defaultValue;
  return (
    <div className="grid grid-cols-[1fr_auto] items-start gap-x-4 gap-y-1">
      <div className="min-w-0">
        <Label htmlFor={`guard-${field.key}`}>{field.label}</Label>
        {field.hint && <p className="text-muted-foreground text-xs">{field.hint}</p>}
      </div>
      <div className="flex items-center gap-2">
        <Input
          id={`guard-${field.key}`}
          type="number"
          inputMode="decimal"
          min={field.min}
          max={field.max}
          step={field.step ?? 1}
          value={Number.isFinite(value) ? value : ""}
          onChange={(e) => onChange(e.target.value === "" ? Number.NaN : Number(e.target.value))}
          className="h-8 w-32 font-mono text-[12px]"
        />
        <span className="text-muted-foreground w-10 text-xs">{field.unit ?? ""}</span>
        <Button
          variant="ghost"
          size="icon"
          className="size-7"
          title={`Reset to default (${formatDefault(defaultValue, field)})`}
          aria-label={`Reset ${field.label} to default`}
          disabled={isDefault}
          onClick={() => onChange(defaultValue)}
        >
          <RotateCcw className="size-3.5" strokeWidth={1.5} />
        </Button>
      </div>
    </div>
  );
}

function ToggleRow({
  id,
  label,
  hint,
  checked,
  defaultValue,
  onChange,
}: {
  id: string;
  label: string;
  hint: string;
  checked: boolean;
  defaultValue: boolean;
  onChange: (value: boolean) => void;
}) {
  return (
    <div className="grid grid-cols-[1fr_auto] items-start gap-x-4">
      <div className="min-w-0">
        <Label htmlFor={id}>{label}</Label>
        <p className="text-muted-foreground text-xs">
          {hint} Default {defaultValue ? "on" : "off"}.
        </p>
      </div>
      <Switch id={id} checked={checked} onCheckedChange={onChange} className="mt-0.5" />
    </div>
  );
}

function formatDefault(value: number, field: NumericField): string {
  return field.unit === "USD" ? `$${value.toFixed(2)}` : value.toLocaleString();
}

/** Mirrors the backend's `validate` ranges so Save says why before a round trip. */
function validateGuards(g: GuardSettings): string | null {
  for (const field of [...BASIC_NUMERIC, ...ADVANCED_NUMERIC]) {
    const v = g[field.key];
    if (!Number.isFinite(v)) return `${field.label} needs a number.`;
    if (v < field.min || v > field.max) {
      return `${field.label} must be between ${formatDefault(field.min, field)} and ${formatDefault(field.max, field)}.`;
    }
    if (!field.step && !Number.isInteger(v)) return `${field.label} must be a whole number.`;
  }
  return null;
}

import { useEffect, useState } from "react";
import { ChevronRight, Info, KeyRound, RotateCcw, SlidersHorizontal } from "lucide-react";

import { SettingsGroup, SettingsShell, type ShellSection } from "@/components/settings/SettingsShell";
import { Button } from "@/components/ui/button";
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
import type { GuardSettings } from "@/lib/ipc";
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
  { key: "provider", label: "Provider", icon: KeyRound, hint: "Endpoint, model, API key" },
  { key: "limits", label: "Limits", icon: SlidersHorizontal, hint: "Repairs, budgets, timeouts" },
  { key: "about", label: "About", icon: Info, hint: "Version, data, prices" },
];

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
    hint: "The engine is killed past this; attached files only.",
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

  const open = section !== null;
  const active: AppSettingsSection = section ?? "provider";

  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const [guards, setGuards] = useState<GuardSettings>(GUARD_DEFAULTS);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [availableModels, setAvailableModels] = useState<string[] | null>(null);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [loadingModels, setLoadingModels] = useState(false);

  // Re-seed whenever the window opens, so a cancelled edit never lingers.
  useEffect(() => {
    if (open && settings) {
      setBaseUrl(settings.providerBaseUrl);
      setModel(settings.model);
      setGuards(settings.guards);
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
      setAvailableModels(await ipc.listModels(url.trim()));
    } catch (e) {
      setAvailableModels(null);
      setModelsError(ipc.describeError(e));
    } finally {
      setLoadingModels(false);
    }
  }

  // §16: the list is fetched once a key is stored — no point before.
  useEffect(() => {
    if (open && settings?.providerBaseUrl && keyStored) void refreshModels(settings.providerBaseUrl);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, keyStored]);

  async function handleSaveProvider() {
    if (!settings) return;
    setBusy(true);
    const ok = await saveSettings({ ...settings, providerBaseUrl: baseUrl, model });
    setStatus(ok ? "Provider settings saved." : "");
    setBusy(false);
    if (ok) void refreshModels(baseUrl);
  }

  async function handleSaveKey() {
    if (!apiKeyInput.trim()) return;
    setBusy(true);
    const ok = await saveApiKey(apiKeyInput.trim());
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

  const limitsProblem = validateGuards(guards);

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
  ) : status ? (
    <span role="status">{status}</span>
  ) : null;

  const footer =
    active === "provider" ? (
      <>
        <Button variant="outline" size="sm" onClick={handleClearKey} disabled={busy || !keyStored}>
          Clear key
        </Button>
        <Button variant="secondary" size="sm" onClick={handleSaveKey} disabled={busy || !apiKeyInput.trim()}>
          Save key
        </Button>
        <Button size="sm" onClick={handleSaveProvider} disabled={busy}>
          Save provider
        </Button>
      </>
    ) : active === "limits" ? (
      <>
        <Button variant="outline" size="sm" onClick={() => setGuards(GUARD_DEFAULTS)} disabled={busy}>
          <RotateCcw className="size-3.5" strokeWidth={1.5} />
          Reset all
        </Button>
        <Button size="sm" onClick={handleSaveLimits} disabled={busy || limitsProblem !== null}>
          Save limits
        </Button>
      </>
    ) : undefined;

  return (
    <SettingsShell
      open={open}
      onOpenChange={(next) => {
        if (!next) closeAppSettings();
      }}
      title="Settings"
      subtitle={appInfo ? `${appInfo.name} ${appInfo.version}` : undefined}
      sections={SECTIONS}
      active={active}
      onSelect={(key) => openAppSettings(key)}
      footer={footer}
      footerNote={note}
    >
      {active === "provider" && (
        <>
          <SettingsGroup
            title="Endpoint"
            description="Any OpenAI-compatible endpoint works — Azure OpenAI, OpenRouter, or a local server."
          >
            <div className="space-y-1.5">
              <Label htmlFor="provider-base-url">Base URL</Label>
              <Input
                id="provider-base-url"
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
                placeholder="https://api.openai.com/v1"
              />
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
                    : "Fetched from the provider once a key is stored; free text otherwise. A model missing from the price table is shown as unpriced."}
              </p>
            </div>
          </SettingsGroup>

          <SettingsGroup
            title="API key"
            description="Stored only in the operating system credential store — never in DevLoop's database, logs, or exports."
          >
            <p className="text-ui">
              Status:{" "}
              <span data-testid="key-status" className="font-medium">
                {keyStored === null ? "checking…" : keyStored ? "key stored" : "no key stored"}
              </span>
            </p>
            <div className="space-y-1.5">
              <Label htmlFor="api-key">{keyStored ? "Replace key" : "Key"}</Label>
              <Input
                id="api-key"
                type="password"
                value={apiKeyInput}
                onChange={(e) => setApiKeyInput(e.target.value)}
                placeholder="sk-…"
                autoComplete="off"
              />
            </div>
          </SettingsGroup>
        </>
      )}

      {active === "limits" && (
        <>
          <p className="text-muted-foreground text-xs">
            Every limit here is enforced by the run loop, whichever tier shows it. Defaults are
            the values in the specification.
          </p>
          <SettingsGroup title="Repairs and budgets">
            {BASIC_NUMERIC.map((field) => (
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

          <button
            type="button"
            onClick={() => setAdvancedOpen((o) => !o)}
            className="text-muted-foreground hover:text-foreground flex items-center gap-1 text-ui"
            aria-expanded={advancedOpen}
          >
            <ChevronRight
              className={cn("size-3.5 transition-transform", advancedOpen && "rotate-90")}
              strokeWidth={1.5}
            />
            Advanced — timeouts, output, context, retention
          </button>

          {advancedOpen && (
            <SettingsGroup title="Advanced">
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
              <dt className="text-muted-foreground">Tauri</dt>
              <dd className="font-mono text-[12px]">{appInfo?.tauriVersion ?? "—"}</dd>
              <dt className="text-muted-foreground">Launches</dt>
              <dd className="font-mono text-[12px]">{launchCount ?? "—"}</dd>
            </dl>
          </SettingsGroup>
          <SettingsGroup
            title="Data"
            description="The database, rolling logs, checkpoint snapshots, and per-run output. The API key is not here; it is in the OS credential store."
          >
            <p className="font-mono text-[12px] break-all">{appInfo?.dataDir ?? "—"}</p>
          </SettingsGroup>
          <SettingsGroup
            title="Prices"
            description="Model prices are data, refreshable without a rebuild: drop a newer model-prices.json in the data directory and restart."
          >
            <p className="text-ui">
              {appInfo ? `${appInfo.priceTableModels.toLocaleString()} priced models` : "—"}
            </p>
            <p className="text-muted-foreground font-mono text-[11px] break-all">
              {appInfo?.priceTableSource ?? ""}
            </p>
          </SettingsGroup>
        </>
      )}
    </SettingsShell>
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

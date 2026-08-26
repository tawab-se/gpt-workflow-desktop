import { useState } from "react";
import type { KeyboardEvent } from "react";
import { FileCode2, Globe2, Mic, Plus, Search, Send, ShieldAlert, Square, Wallet, X } from "lucide-react";

import { ContextFilesDialog } from "@/components/chat/ContextFilesDialog";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { useSpeechRecognition } from "@/hooks/useSpeechRecognition";
import { formatCostTotal, formatUsd } from "@/lib/cost";
import { cn } from "@/lib/utils";
import { useChatStore } from "@/store/useChatStore";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useAppStore } from "@/store/useAppStore";

/**
 * §20: multi-line input. Plain Enter sends, Shift+Enter (or Ctrl/Cmd+Enter)
 * inserts a newline — the common chat-app convention.
 *
 * The plus icon inside the input and `@` open a project context picker;
 * chosen files show as chips and go with this message only. The draft and
 * context files feed `useContextStore`, which previews context and
 * token usage before sending. Model and repair limits stay in Settings so
 * this composer remains focused on the request.
 */
interface ComposerProps {
  projectId: number;
  conversationId: number | null;
  discoveryEnabled: boolean;
  isStreaming: boolean;
  disabledReason: string | null;
  onSend: (content: string, contextPaths: string[]) => Promise<boolean>;
  onStop: () => Promise<boolean>;
  variant?: "hero" | "docked";
}

export function Composer({
  projectId,
  conversationId,
  discoveryEnabled,
  isStreaming,
  disabledReason,
  onSend,
  onStop,
  variant = "docked",
}: ComposerProps) {
  const [value, setValue] = useState("");
  const [contextOpen, setContextOpen] = useState(false);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const setDraft = useContextStore((s) => s.setDraft);
  const contextFiles = useContextStore((s) => s.contextFiles);
  const addContextFiles = useContextStore((s) => s.addContextFiles);
  const removeContextFile = useContextStore((s) => s.removeContextFile);
  const clearContextFiles = useContextStore((s) => s.clearContextFiles);
  const unavailable = useContextStore((s) => s.unavailable);
  const budgetWarning = useChatStore((s) => s.budgetWarning);
  const dismissBudgetWarning = useChatStore((s) => s.dismissBudgetWarning);
  const sendError = useChatStore((s) => s.messageError);
  const chatError = useChatStore((s) => s.messageError ?? s.streamError ?? s.conversationError);
  const sending = useChatStore((s) => s.sending);
  const stopping = useChatStore((s) => s.stopping);
  const dismissError = useChatStore((s) => s.dismissError);
  const providerNotice = useChatStore((s) => s.providerNotice);
  const dismissProviderNotice = useChatStore((s) => s.dismissProviderNotice);
  const usage = useChatStore((s) => s.usage);
  const settings = useAppStore((s) => s.settings);
  const preview = useContextStore((s) => s.preview);
  const previewing = useContextStore((s) => s.previewing);

  const disabled = disabledReason !== null;
  const canSend = !disabled && !isStreaming && !sending && value.trim().length > 0;
  const speech = useSpeechRecognition();

  function handleChange(next: string) {
    setValue(next);
    setDraft(projectId, conversationId, next);
  }

  async function handleSend() {
    if (!canSend) return;
    if (speech.listening) speech.stop();
    const accepted = await onSend(value.trim(), contextFiles);
    if (!accepted) return;
    setValue("");
    clearContextFiles();
    setDraft(projectId, conversationId, "");
  }

  function toggleDictation() {
    if (speech.listening) {
      speech.stop();
      return;
    }
    speech.start(value, handleChange);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "@" && !disabled) {
      // `@` at the start of a word opens the picker (U5), Codex-style.
      const { selectionStart, value: text } = event.currentTarget;
      const before = selectionStart > 0 ? text[selectionStart - 1] : " ";
      if (/\s/.test(before)) {
        event.preventDefault();
        setContextOpen(true);
      }
      return;
    }
    if (event.key !== "Enter") return;
    if (event.shiftKey) return; // Shift+Enter falls through and inserts a newline.
    event.preventDefault();
    void handleSend();
  }

  const retrievalLabel = unavailable || !discoveryEnabled
    ? "Selected context only"
    : settings?.agenticRetrievalEnabled
      ? "Agent can search project"
      : "Project discovery on";

  return (
    <div className={cn("shrink-0", variant === "docked" ? "px-4 pt-2 pb-4" : "w-full")}>
      <div className="mx-auto max-w-[var(--transcript-width)] space-y-2">
        {budgetWarning && (
          <div className="border-warning/40 bg-warning/10 text-warning flex items-center gap-2 rounded-md border px-2 py-1.5 text-ui">
            <Wallet className="size-3.5 shrink-0" strokeWidth={1.5} />
            <span className="min-w-0 flex-1">
              {formatUsd(budgetWarning.spentUsd)} of today&apos;s {formatUsd(budgetWarning.limitUsd)} budget
              is spent — 80 % reached.
            </span>
            <button type="button" onClick={dismissBudgetWarning} aria-label="Dismiss budget warning" className="shrink-0">
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
        )}

        {chatError && (
          <div
            role="alert"
            className="border-destructive/40 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui"
          >
            <span className="min-w-0 flex-1 break-words">{chatError}</span>
            {sendError && value.trim() && !isStreaming && (
              <Button size="sm" variant="ghost" className="h-6 shrink-0" disabled={sending} onClick={() => void handleSend()}>
                Retry
              </Button>
            )}
            <button type="button" onClick={dismissError} aria-label="Dismiss error" className="shrink-0">
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
        )}
        {providerNotice && (
          <div className="border-border bg-muted text-muted-foreground flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui">
            <span className="min-w-0 flex-1 break-words">{providerNotice}</span>
            <button type="button" onClick={dismissProviderNotice} aria-label="Dismiss provider notice" className="shrink-0"><X className="size-3.5" /></button>
          </div>
        )}

        {speech.error && (
          <div
            role="alert"
            className="border-destructive/40 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui"
          >
            <span className="min-w-0 flex-1 break-words">{speech.error}</span>
          </div>
        )}

        {unavailable && (
          <div
            className="border-warning/40 bg-warning/10 text-warning flex w-full items-center gap-2 rounded-md border px-2 py-1.5 text-left text-ui"
            title={unavailable}
          >
            <ShieldAlert className="size-3.5 shrink-0" strokeWidth={1.5} />
            Discovery unavailable — selected context only.
          </div>
        )}

        <div className={cn(
          "border-border bg-composer rounded-lg border p-2 transition-colors",
          "focus-within:border-ring/70",
          variant === "hero" && "bg-card",
        )}>
        {contextFiles.length > 0 && (
          <ul className="flex flex-wrap gap-1.5 px-1 pt-1" aria-label="Selected context files">
            {contextFiles.map((path) => (
              <li
                key={path}
                className="border-border bg-muted text-foreground flex items-center gap-1 rounded-md border px-2 py-0.5 font-mono text-xs"
                title={path}
              >
                <FileCode2 className="size-3 shrink-0" strokeWidth={1.5} />
                <span className="max-w-64 truncate">{path}</span>
                <button
                  type="button"
                  onClick={() => removeContextFile(path)}
                  aria-label={`Remove ${path} from context`}
                  className="text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3" strokeWidth={1.5} />
                </button>
              </li>
            ))}
          </ul>
        )}

        <div className="relative mt-1">
          <Textarea
            value={value}
            onChange={(e) => handleChange(e.target.value)}
            onKeyDown={handleKeyDown}
            disabled={disabled}
            rows={variant === "hero" ? 4 : 2}
            className="max-h-48 min-h-20 border-0 bg-transparent px-2 py-2 pb-3 text-sm shadow-none focus-visible:border-transparent focus-visible:ring-0"
            placeholder={
              disabledReason ??
              (discoveryEnabled
                ? "Ask for a change… (Enter to send, Shift+Enter for a new line, @ to add context)"
                : "Ask for a change… (@ or the + to add files to context)")
            }
            aria-label="Message"
          />
        </div>

        <div className="flex min-h-8 items-center gap-1 px-1">
          <ComposerIconButton
            label="Add context"
            icon={Plus}
            disabled={disabled}
            onClick={() => setContextOpen(true)}
          />
          <ComposerIconButton
            label={speech.listening ? "Stop voice input" : "Start voice input"}
            icon={Mic}
            disabled={disabled || !speech.supported}
            active={speech.listening}
            onClick={toggleDictation}
          />

          <div className="text-muted-foreground ml-1 flex min-w-0 items-center gap-1.5 text-xs">
            <Search className="size-3 shrink-0" strokeWidth={1.5} />
            <span className="truncate">{retrievalLabel}</span>
            {settings?.webSearchEnabled && (
              <span className="hidden items-center gap-1 sm:flex">
                <span>·</span><Globe2 className="size-3" strokeWidth={1.5} /> Web
              </span>
            )}
            {previewing ? <span>· resolving…</span> : preview ? <span>· {preview.totalTokens.toLocaleString()} tokens</span> : null}
          </div>

          <div className="text-muted-foreground ml-auto hidden shrink-0 items-center gap-2 text-xs md:flex">
            <span className="max-w-36 truncate" title={settings?.model}>{settings?.model || "No model"}</span>
            <span>· {formatCostTotal(usage?.conversation)}</span>
          </div>

          {isStreaming ? (
            <Button size="sm" variant="outline" className="ml-1 h-7" disabled={stopping} onClick={() => void onStop()}>
              <Square className="size-3.5" strokeWidth={1.5} />
              {stopping ? "Stopping…" : "Stop"}
            </Button>
          ) : (
            <Button size="sm" className="ml-1 h-7" onClick={() => void handleSend()} disabled={!canSend}>
              <Send className="size-3.5" strokeWidth={1.5} />
              {sending ? "Sending…" : "Send"}
            </Button>
          )}
        </div>
        </div>

        {!discoveryEnabled && !disabledReason && (
          <p className="text-muted-foreground text-xs">
            Discovery is off for this project — add the files you want included as context.
          </p>
        )}
        {disabledReason && (
          <div className="flex items-center justify-between gap-3 text-ui">
            <p className="text-muted-foreground">{disabledReason}</p>
            <Button size="sm" variant="outline" onClick={() => openAppSettings("provider")}>
              Connect AI
            </Button>
          </div>
        )}
      </div>

      <ContextFilesDialog
        open={contextOpen}
        onOpenChange={setContextOpen}
        projectId={projectId}
        selectedPaths={contextFiles}
        onAdd={addContextFiles}
      />
    </div>
  );
}

function ComposerIconButton({
  label,
  icon: Icon,
  disabled,
  active = false,
  onClick,
}: {
  label: string;
  icon: typeof Mic;
  disabled: boolean;
  active?: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      size="icon"
      variant="ghost"
      className={cn(
        "text-muted-foreground hover:text-foreground size-7",
        active && "text-destructive hover:text-destructive animate-pulse",
      )}
      disabled={disabled}
      onClick={onClick}
      aria-label={label}
      title={label}
    >
      <Icon className="size-4" strokeWidth={1.5} />
    </Button>
  );
}

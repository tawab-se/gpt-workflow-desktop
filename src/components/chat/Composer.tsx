import { useState } from "react";
import type { KeyboardEvent } from "react";
import { Paperclip, Send, ShieldAlert, Square, Wallet, X } from "lucide-react";

import { AttachFilesDialog } from "@/components/chat/AttachFilesDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { MAX_REPAIR_ATTEMPTS } from "@/lib/constants";
import { formatCostTotal, formatUsd } from "@/lib/cost";
import { useChatStore } from "@/store/useChatStore";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * §20: multi-line input, send on Ctrl+Enter, an attempt-limit indicator, a
 * live cost readout (decision D13). Ctrl+Enter sends; Shift+Enter and plain
 * Enter insert a newline.
 *
 * Attachments (UX change U5): the paperclip and `@` open a picker; chosen
 * files show as chips and go with this message only. The draft and the
 * attachments feed `useContextStore`, so the Files tab and the token readout
 * show what will be sent before it is sent (§17).
 */
interface ComposerProps {
  model: string;
  projectId: number;
  conversationId: number | null;
  discoveryEnabled: boolean;
  isStreaming: boolean;
  disabledReason: string | null;
  maxRepairAttempts?: number;
  onSend: (content: string, attachedPaths: string[]) => void;
  onStop: () => void;
}

export function Composer({
  model,
  projectId,
  conversationId,
  discoveryEnabled,
  isStreaming,
  disabledReason,
  maxRepairAttempts = MAX_REPAIR_ATTEMPTS,
  onSend,
  onStop,
}: ComposerProps) {
  const [value, setValue] = useState("");
  const [attachOpen, setAttachOpen] = useState(false);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const setPanelTab = useLayoutStore((s) => s.setPanelTab);
  const setDraft = useContextStore((s) => s.setDraft);
  const attachments = useContextStore((s) => s.attachments);
  const addAttachments = useContextStore((s) => s.addAttachments);
  const removeAttachment = useContextStore((s) => s.removeAttachment);
  const clearAttachments = useContextStore((s) => s.clearAttachments);
  const preview = useContextStore((s) => s.preview);
  const previewing = useContextStore((s) => s.previewing);
  const unavailable = useContextStore((s) => s.unavailable);
  const usage = useChatStore((s) => s.usage);
  const budgetWarning = useChatStore((s) => s.budgetWarning);
  const dismissBudgetWarning = useChatStore((s) => s.dismissBudgetWarning);
  const chatError = useChatStore((s) => s.error);
  const dismissError = useChatStore((s) => s.dismissError);

  const disabled = disabledReason !== null;
  const canSend = !disabled && !isStreaming && value.trim().length > 0;

  function handleChange(next: string) {
    setValue(next);
    setDraft(projectId, conversationId, next);
  }

  function handleSend() {
    if (!canSend) return;
    onSend(value.trim(), attachments);
    setValue("");
    clearAttachments();
    setDraft(projectId, conversationId, "");
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "@" && !disabled) {
      // `@` at the start of a word opens the picker (U5), Codex-style.
      const { selectionStart, value: text } = event.currentTarget;
      const before = selectionStart > 0 ? text[selectionStart - 1] : " ";
      if (/\s/.test(before)) {
        event.preventDefault();
        setAttachOpen(true);
      }
      return;
    }
    if (event.key !== "Enter") return;
    if (event.ctrlKey || event.metaKey) {
      event.preventDefault();
      handleSend();
    }
    // Shift+Enter and plain Enter fall through and insert a newline.
  }

  const includedCount = preview?.rows.filter((r) => r.included).length ?? 0;

  return (
    <div className="border-border shrink-0 border-t p-3">
      <div className="mx-auto max-w-3xl space-y-2">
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
            <button type="button" onClick={dismissError} aria-label="Dismiss error" className="shrink-0">
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
        )}

        {unavailable && (
          <button
            type="button"
            onClick={() => setPanelTab("files")}
            className="border-warning/40 bg-warning/10 text-warning flex w-full items-center gap-2 rounded-md border px-2 py-1.5 text-left text-ui"
            title={unavailable}
          >
            <ShieldAlert className="size-3.5 shrink-0" strokeWidth={1.5} />
            Discovery unavailable — attached files only.
          </button>
        )}

        {attachments.length > 0 && (
          <ul className="flex flex-wrap gap-1.5" aria-label="Attached files">
            {attachments.map((path) => (
              <li
                key={path}
                className="border-border bg-muted text-foreground flex items-center gap-1 rounded-md border px-2 py-0.5 font-mono text-[11px]"
                title={path}
              >
                <Paperclip className="size-3 shrink-0" strokeWidth={1.5} />
                <span className="max-w-64 truncate">{path}</span>
                <button
                  type="button"
                  onClick={() => removeAttachment(path)}
                  aria-label={`Remove ${path}`}
                  className="text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3" strokeWidth={1.5} />
                </button>
              </li>
            ))}
          </ul>
        )}

        <Textarea
          value={value}
          onChange={(e) => handleChange(e.target.value)}
          onKeyDown={handleKeyDown}
          disabled={disabled}
          rows={3}
          placeholder={
            disabledReason ??
            (discoveryEnabled
              ? "Ask for a change… (Ctrl+Enter to send, @ to attach a file)"
              : "Ask for a change… (@ or the paperclip to attach the files to send)")
          }
          aria-label="Message"
        />

        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <Button
              size="sm"
              variant="ghost"
              className="text-muted-foreground hover:text-foreground h-7 px-2"
              disabled={disabled}
              onClick={() => setAttachOpen(true)}
              title="Attach files to this message"
            >
              <Paperclip className="size-3.5" strokeWidth={1.5} />
              Attach
            </Button>
            <button
              type="button"
              onClick={() => openAppSettings("provider")}
              className="text-muted-foreground hover:text-foreground truncate font-mono text-[11px]"
              title="Open Settings"
            >
              {model || "no model set"}
            </button>
            <Badge variant="default" title="Maximum automatic repair attempts">
              {maxRepairAttempts} repair max
            </Badge>
            {preview && (
              <button
                type="button"
                onClick={() => setPanelTab("files")}
                className="text-muted-foreground hover:text-foreground font-mono text-[11px]"
                title="Context that will be sent — open the Files tab"
              >
                {previewing
                  ? "…"
                  : `${includedCount} file${includedCount === 1 ? "" : "s"} · ~${preview.totalTokens.toLocaleString()} tokens`}
              </button>
            )}
            {usage && (
              <span
                className="text-muted-foreground font-mono text-[11px]"
                title={`This conversation: ${formatCostTotal(usage.conversation)} · today: ${formatCostTotal(usage.today)} · this project all time: ${formatCostTotal(usage.project)}`}
              >
                {formatCostTotal(usage.conversation)}
              </span>
            )}
          </div>

          {isStreaming ? (
            <Button size="sm" variant="outline" onClick={onStop}>
              <Square className="size-3.5" strokeWidth={1.5} />
              Stop
            </Button>
          ) : (
            <Button size="sm" onClick={handleSend} disabled={!canSend}>
              <Send className="size-3.5" strokeWidth={1.5} />
              Send
            </Button>
          )}
        </div>

        {!discoveryEnabled && !disabledReason && (
          <p className="text-muted-foreground text-[11px]">
            Discovery is off for this project — attach the files you want sent.
          </p>
        )}
        {disabledReason && <p className="text-muted-foreground text-[11px]">{disabledReason}</p>}
      </div>

      <AttachFilesDialog
        open={attachOpen}
        onOpenChange={setAttachOpen}
        projectId={projectId}
        attached={attachments}
        onAttach={addAttachments}
      />
    </div>
  );
}

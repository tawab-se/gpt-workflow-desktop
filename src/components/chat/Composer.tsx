import { useState } from "react";
import type { KeyboardEvent } from "react";
import { Mic, Paperclip, Plus, Send, ShieldAlert, Square, Wallet, X } from "lucide-react";

import { AttachFilesDialog } from "@/components/chat/AttachFilesDialog";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { useSpeechRecognition } from "@/hooks/useSpeechRecognition";
import { formatUsd } from "@/lib/cost";
import { cn } from "@/lib/utils";
import { useChatStore } from "@/store/useChatStore";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * §20: multi-line input. Plain Enter sends, Shift+Enter (or Ctrl/Cmd+Enter)
 * inserts a newline — the common chat-app convention.
 *
 * Attachments (UX change U5): the plus icon inside the input and `@` open a
 * picker; chosen files show as chips and go with this message only. The
 * draft and the attachments feed `useContextStore`, so the Files tab shows
 * what will be sent before it is sent (§17). Model, repair-attempt limit,
 * and the live file/cost readout that used to sit below the input now live
 * only in Settings and the Files tab — this composer stays just the input.
 */
interface ComposerProps {
  projectId: number;
  conversationId: number | null;
  discoveryEnabled: boolean;
  isStreaming: boolean;
  disabledReason: string | null;
  onSend: (content: string, attachedPaths: string[]) => void;
  onStop: () => void;
}

export function Composer({
  projectId,
  conversationId,
  discoveryEnabled,
  isStreaming,
  disabledReason,
  onSend,
  onStop,
}: ComposerProps) {
  const [value, setValue] = useState("");
  const [attachOpen, setAttachOpen] = useState(false);
  const setPanelTab = useLayoutStore((s) => s.setPanelTab);
  const setDraft = useContextStore((s) => s.setDraft);
  const attachments = useContextStore((s) => s.attachments);
  const addAttachments = useContextStore((s) => s.addAttachments);
  const removeAttachment = useContextStore((s) => s.removeAttachment);
  const clearAttachments = useContextStore((s) => s.clearAttachments);
  const unavailable = useContextStore((s) => s.unavailable);
  const budgetWarning = useChatStore((s) => s.budgetWarning);
  const dismissBudgetWarning = useChatStore((s) => s.dismissBudgetWarning);
  const chatError = useChatStore((s) => s.error);
  const dismissError = useChatStore((s) => s.dismissError);

  const disabled = disabledReason !== null;
  const canSend = !disabled && !isStreaming && value.trim().length > 0;
  const speech = useSpeechRecognition();

  function handleChange(next: string) {
    setValue(next);
    setDraft(projectId, conversationId, next);
  }

  function handleSend() {
    if (!canSend) return;
    if (speech.listening) speech.stop();
    onSend(value.trim(), attachments);
    setValue("");
    clearAttachments();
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
        setAttachOpen(true);
      }
      return;
    }
    if (event.key !== "Enter") return;
    if (event.shiftKey) return; // Shift+Enter falls through and inserts a newline.
    event.preventDefault();
    handleSend();
  }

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

        {speech.error && (
          <div
            role="alert"
            className="border-destructive/40 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui"
          >
            <span className="min-w-0 flex-1 break-words">{speech.error}</span>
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

        <div className="relative">
          <Textarea
            value={value}
            onChange={(e) => handleChange(e.target.value)}
            onKeyDown={handleKeyDown}
            disabled={disabled}
            rows={3}
            className="pb-9"
            placeholder={
              disabledReason ??
              (discoveryEnabled
                ? "Ask for a change… (Enter to send, Shift+Enter for a new line, @ to attach a file)"
                : "Ask for a change… (@ or the + to attach the files to send)")
            }
            aria-label="Message"
          />
          <Button
            size="icon"
            variant="ghost"
            className="text-muted-foreground hover:text-foreground absolute bottom-2 left-2 size-6 rounded-full"
            disabled={disabled}
            onClick={() => setAttachOpen(true)}
            aria-label="Attach files to this message"
            title="Attach files to this message"
          >
            <Plus className="size-4" strokeWidth={1.5} />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            className={cn(
              "absolute bottom-2 left-9 size-6 rounded-full",
              speech.listening
                ? "text-destructive hover:text-destructive animate-pulse"
                : "text-muted-foreground hover:text-foreground",
            )}
            disabled={disabled || !speech.supported}
            onClick={toggleDictation}
            aria-label={speech.listening ? "Stop voice input" : "Start voice input"}
            title={
              speech.supported
                ? speech.listening
                  ? "Stop voice input"
                  : "Dictate — speak and it types as you talk"
                : "Voice input isn't supported in this browser"
            }
          >
            <Mic className="size-4" strokeWidth={1.5} />
          </Button>
        </div>

        <div className="flex items-center justify-end gap-2">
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

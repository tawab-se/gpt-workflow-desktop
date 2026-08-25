import { useState } from "react";
import type { KeyboardEvent } from "react";
import { Send, Square } from "lucide-react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { MAX_REPAIR_ATTEMPTS } from "@/lib/constants";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * §20: multi-line input, send on Ctrl+Enter, an attempt-limit indicator.
 * §20 wins over the client's mockup (which sent on Enter) per the phase
 * file: Ctrl+Enter sends, Shift+Enter and plain Enter both insert a newline.
 *
 * The cost slot (decision C6) renders nothing until Phase 7 — no placeholder,
 * no "$0.00" — so there is deliberately no cost element in this footer.
 */
interface ComposerProps {
  model: string;
  isStreaming: boolean;
  disabledReason: string | null;
  onSend: (content: string) => void;
  onStop: () => void;
}

export function Composer({
  model,
  isStreaming,
  disabledReason,
  onSend,
  onStop,
}: ComposerProps) {
  const [value, setValue] = useState("");
  const setSettingsOpen = useLayoutStore((s) => s.setSettingsOpen);

  const disabled = disabledReason !== null;
  const canSend = !disabled && !isStreaming && value.trim().length > 0;

  function handleSend() {
    if (!canSend) return;
    onSend(value.trim());
    setValue("");
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter") return;
    if (event.ctrlKey || event.metaKey) {
      event.preventDefault();
      handleSend();
      return;
    }
    // Shift+Enter and plain Enter both fall through to the textarea's default
    // behaviour and insert a newline — a code-heavy tool should not send on
    // Enter alone.
  }

  return (
    <div className="border-border shrink-0 border-t p-3">
      <div className="mx-auto max-w-3xl space-y-2">
        <Textarea
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={handleKeyDown}
          disabled={disabled}
          rows={3}
          placeholder={disabledReason ?? "Ask for a change… (Ctrl+Enter to send)"}
          aria-label="Message"
        />

        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <button
              type="button"
              onClick={() => setSettingsOpen(true)}
              className="text-muted-foreground hover:text-foreground truncate font-mono text-[11px]"
              title="Open Settings"
            >
              {model || "no model set"}
            </button>
            <Badge variant="default" title="Maximum automatic repair attempts">
              {MAX_REPAIR_ATTEMPTS} repair max
            </Badge>
            {/* Cost slot intentionally empty until Phase 7 (decision C6). */}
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

        {disabledReason && (
          <p className="text-muted-foreground text-[11px]">{disabledReason}</p>
        )}
      </div>
    </div>
  );
}

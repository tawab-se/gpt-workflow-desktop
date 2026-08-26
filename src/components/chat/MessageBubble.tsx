import { memo } from "react";
import { Sparkles } from "lucide-react";

import type { ChatMessage } from "@/lib/ipc";
import { ChangesetCard } from "@/components/chat/ChangesetCard";
import { StreamingMessage } from "@/components/chat/StreamingMessage";
import { ToolResultMessage } from "@/components/chat/ToolResultMessage";
import { AgentActivity } from "@/components/chat/AgentActivity";
import * as ipc from "@/lib/ipc";

/**
 * One transcript row. User messages are a right-weighted card; assistant
 * messages render full width with no bubble, as in Claude/Codex (spec
 * quote, W5), followed by the changeset card when the row carries one
 * (section 20, phase-3 W6). `system` rows never reach the transcript —
 * the system prompt is assembled server-side — but the switch is exhaustive
 * so a future role cannot silently vanish.
 */
interface MessageBubbleProps {
  message: ChatMessage;
  isStreaming: boolean;
}

export const MessageBubble = memo(function MessageBubble({ message, isStreaming }: MessageBubbleProps) {
  if (message.role === "user") {
    return (
      <div className="flex justify-end">
        <div className="bg-muted text-foreground max-w-[82%] rounded-lg px-3.5 py-2.5 text-sm leading-relaxed whitespace-pre-wrap">
          {message.content}
        </div>
      </div>
    );
  }

  if (message.role === "tool_result") {
    return <ToolResultMessage content={message.content} />;
  }

  if (message.role === "assistant") {
    let citations: Array<{ title: string; url: string }> = [];
    try { citations = JSON.parse(message.annotationsJson); } catch { citations = []; }
    return (
      <article className="space-y-2.5">
        <div className="text-muted-foreground flex items-center gap-1.5 text-[11px] font-medium">
          <span className="bg-primary/15 text-primary grid size-5 place-items-center rounded-md">
            <Sparkles className="size-3" strokeWidth={1.5} />
          </span>
          DevLoop agent
          {isStreaming && <span className="bg-primary size-1.5 animate-pulse rounded-full" />}
          {!isStreaming && message.deliveryStatus === "failed" && (
            <span className="text-destructive">Failed</span>
          )}
          {!isStreaming && message.deliveryStatus === "cancelled" && (
            <span className="text-muted-foreground">Stopped</span>
          )}
        </div>
        <AgentActivity messageId={message.id} />
        {(message.content.length > 0 || message.changesetId === null) && (
          <StreamingMessage content={message.content} isStreaming={isStreaming} />
        )}
        {message.changesetId !== null && <ChangesetCard changesetId={message.changesetId} />}
        {citations.length > 0 && (
          <div className="flex flex-wrap gap-1.5" aria-label="Sources">
            {citations.map((citation, index) => (
              <button key={`${citation.url}-${index}`} type="button" onClick={() => void ipc.openAppUrl(citation.url)}
                className="border-border text-muted-foreground hover:text-foreground rounded-md border px-2 py-1 text-[11px]">
                {index + 1}. {citation.title}
              </button>
            ))}
          </div>
        )}
      </article>
    );
  }

  // "system" — not expected to render, but every role needs a rendering so
  // an unexpected row is visible instead of silently dropped.
  return (
    <p className="text-muted-foreground font-mono text-[11px] whitespace-pre-wrap">
      {message.content}
    </p>
  );
});

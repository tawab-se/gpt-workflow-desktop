import type { ChatMessage } from "@/lib/ipc";
import { StreamingMessage } from "@/components/chat/StreamingMessage";
import { ToolResultMessage } from "@/components/chat/ToolResultMessage";

/**
 * One transcript row. User messages are a right-weighted card; assistant
 * messages render full width with no bubble, as in Claude/Codex (spec
 * quote, W5). `system` rows never reach the transcript — Phase 2's system
 * prompt is assembled server-side and never stored as a displayed message
 * role the UI renders here — but the switch is exhaustive so a future role
 * cannot silently vanish.
 */
interface MessageBubbleProps {
  message: ChatMessage;
  isStreaming: boolean;
}

export function MessageBubble({ message, isStreaming }: MessageBubbleProps) {
  if (message.role === "user") {
    return (
      <div className="flex justify-end">
        <div className="bg-muted text-foreground max-w-[85%] rounded-lg px-3.5 py-2.5 text-ui whitespace-pre-wrap">
          {message.content}
        </div>
      </div>
    );
  }

  if (message.role === "tool_result") {
    return <ToolResultMessage content={message.content} />;
  }

  if (message.role === "assistant") {
    return <StreamingMessage content={message.content} isStreaming={isStreaming} />;
  }

  // "system" — not expected to render, but every role needs a rendering so
  // an unexpected row is visible instead of silently dropped.
  return (
    <p className="text-muted-foreground font-mono text-[11px] whitespace-pre-wrap">
      {message.content}
    </p>
  );
}

import { useEffect, useRef } from "react";
import { MessageSquare } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { MessageBubble } from "@/components/chat/MessageBubble";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { ChatMessage } from "@/lib/ipc";

/**
 * The message list. Auto-scrolls to the newest message on every change,
 * including streaming deltas, so the caret stays in view without the user
 * having to scroll manually mid-stream.
 */
interface TranscriptProps {
  messages: ChatMessage[];
  streamingMessageId: number | null;
  loading: boolean;
}

export function Transcript({ messages, streamingMessageId, loading }: TranscriptProps) {
  const bottomRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "end" });
  }, [messages, streamingMessageId]);

  if (loading) {
    return (
      <div className="text-muted-foreground grid h-full place-items-center text-ui">
        Loading conversation…
      </div>
    );
  }

  if (messages.length === 0) {
    return (
      <EmptyState
        icon={MessageSquare}
        title="Say what you want changed"
        description="Ask for a change and DevLoop proposes it as a reviewable diff. Nothing is written to disk until you click Apply."
      />
    );
  }

  return (
    <ScrollArea className="h-full">
      <div className="mx-auto max-w-3xl space-y-4 px-4 py-6">
        {messages.map((message) => (
          <MessageBubble
            key={message.id}
            message={message}
            isStreaming={message.id === streamingMessageId}
          />
        ))}
        <div ref={bottomRef} />
      </div>
    </ScrollArea>
  );
}

import { useEffect, useRef, useState } from "react";
import { ArrowDown, MessageSquare } from "lucide-react";

import { MessageBubble } from "@/components/chat/MessageBubble";
import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import type { ChatMessage } from "@/lib/ipc";

interface TranscriptProps {
  messages: ChatMessage[];
  streamingMessageId: number | null;
  loading: boolean;
}

/** Transcript that follows a stream only while the reader stays near the bottom. */
export function Transcript({ messages, streamingMessageId, loading }: TranscriptProps) {
  const viewportRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const [showJump, setShowJump] = useState(false);

  const scrollToLatest = (behavior: ScrollBehavior = "smooth") => {
    const viewport = viewportRef.current;
    if (!viewport) return;
    followRef.current = true;
    setShowJump(false);
    viewport.scrollTo({ top: viewport.scrollHeight, behavior });
  };

  useEffect(() => {
    const viewport = viewportRef.current;
    if (!viewport) return;
    if (followRef.current) {
      viewport.scrollTo({ top: viewport.scrollHeight, behavior: "auto" });
      setShowJump(false);
    } else if (streamingMessageId !== null) {
      setShowJump(true);
    }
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
        title="What do you want to change?"
        description="Describe the task. DevAssist explores the project and returns a reviewable proposal before writing anything."
      />
    );
  }

  return (
    <div className="relative h-full min-h-0">
      <div
        ref={viewportRef}
        className="h-full overflow-y-auto overscroll-contain"
        onScroll={(event) => {
          const viewport = event.currentTarget;
          const distance = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight;
          followRef.current = distance < 96;
          if (followRef.current) setShowJump(false);
        }}
      >
        <div className="mx-auto w-full max-w-[var(--transcript-width)] space-y-6 px-5 pt-7 pb-32">
          {messages.map((message) => (
            <MessageBubble
              key={message.id}
              message={message}
              isStreaming={message.id === streamingMessageId}
            />
          ))}
        </div>
      </div>

      {showJump && (
        <Button
          size="sm"
          variant="secondary"
          className="border-border absolute bottom-4 left-1/2 h-8 -translate-x-1/2 border"
          onClick={() => scrollToLatest()}
        >
          <ArrowDown className="size-3.5" strokeWidth={1.5} />
          Jump to latest
        </Button>
      )}
    </div>
  );
}

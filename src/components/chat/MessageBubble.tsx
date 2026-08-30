import { memo, useEffect, useState } from "react";
import { Sparkles } from "lucide-react";

import type { AttachmentMeta, ChatMessage } from "@/lib/ipc";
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
        <div className="max-w-[82%] space-y-2">
          {message.localPreviewUrls && message.localPreviewUrls.length > 0 && (
            <ImageThumbnails urls={message.localPreviewUrls} />
          )}
          {!message.localPreviewUrls && <MessageAttachments messageId={message.id} />}
          <div className="bg-muted text-foreground rounded-lg px-3.5 py-2.5 text-sm leading-relaxed whitespace-pre-wrap">
            {message.content}
          </div>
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
          DevAssist agent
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

function ImageThumbnails({ urls }: { urls: string[] }) {
  return (
    <ul className="flex flex-wrap justify-end gap-1.5" aria-label="Attached images">
      {urls.map((url, index) => (
        <li key={index}>
          <img src={url} alt="Attached" className="border-border size-24 rounded-md border object-cover" />
        </li>
      ))}
    </ul>
  );
}

/**
 * A message loaded from history (not just sent this session) only has
 * attachment metadata (id, mime type, size) until asked — the bytes are
 * fetched on demand, one call per attachment, the first time this row
 * renders, rather than the transcript load fetching every image up front.
 */
function MessageAttachments({ messageId }: { messageId: number }) {
  const [metas, setMetas] = useState<AttachmentMeta[] | null>(null);

  useEffect(() => {
    let cancelled = false;
    void ipc.listMessageAttachments(messageId).then((rows) => {
      if (!cancelled) setMetas(rows);
    }).catch(() => {
      if (!cancelled) setMetas([]);
    });
    return () => {
      cancelled = true;
    };
  }, [messageId]);

  if (!metas || metas.length === 0) return null;

  return (
    <ul className="flex flex-wrap justify-end gap-1.5" aria-label="Attached images">
      {metas.map((meta) => (
        <AttachmentThumbnail key={meta.id} attachmentId={meta.id} />
      ))}
    </ul>
  );
}

function AttachmentThumbnail({ attachmentId }: { attachmentId: number }) {
  const [url, setUrl] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void ipc.getAttachmentData(attachmentId).then((data) => {
      if (!cancelled && data) setUrl(`data:${data.mimeType};base64,${data.dataBase64}`);
    }).catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [attachmentId]);

  if (!url) {
    return <li className="border-border bg-muted size-24 animate-pulse rounded-md border" />;
  }
  return (
    <li>
      <img src={url} alt="Attached" className="border-border size-24 rounded-md border object-cover" />
    </li>
  );
}

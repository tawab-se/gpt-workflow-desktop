import { Streamdown } from "streamdown";

import { cn } from "@/lib/utils";

/**
 * Assistant prose, rendered as markdown via `streamdown`.
 *
 * Decision C3: Phase 2's system prompt asks for prose only, so this never
 * renders a changeset card — that is Phase 3. `isStreaming` only controls the
 * accent caret; the text itself always comes from `useChatStore`, appended as
 * `message:delta` events arrive.
 */
interface StreamingMessageProps {
  content: string;
  isStreaming: boolean;
}

export function StreamingMessage({ content, isStreaming }: StreamingMessageProps) {
  return (
    <div
      className={cn(
        "text-foreground max-w-none text-ui leading-relaxed",
        "[&_p]:my-2 [&_p:first-child]:mt-0 [&_p:last-child]:mb-0",
        "[&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:rounded-md [&_pre]:border [&_pre]:border-border [&_pre]:bg-muted [&_pre]:p-3",
        "[&_code]:font-mono [&_code]:text-[0.85em]",
        "[&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-5 [&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-5",
        "[&_a]:text-primary [&_a]:underline [&_a]:underline-offset-2",
      )}
    >
      {content.length > 0 ? (
        <Streamdown>{content}</Streamdown>
      ) : isStreaming ? (
        <span className="text-muted-foreground">Thinking…</span>
      ) : null}
      {isStreaming && (
        <span
          aria-hidden="true"
          className="bg-primary ml-0.5 inline-block h-[1em] w-[2px] translate-y-[0.15em] animate-pulse"
        />
      )}
    </div>
  );
}

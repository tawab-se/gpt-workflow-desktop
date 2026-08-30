import { useEffect, useState } from "react";
import { Check, Circle, Loader2, MessageCircleQuestion } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import * as ipc from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useAgentActivityStore } from "@/store/useAgentActivityStore";
import { useChatStore } from "@/store/useChatStore";

export function AgentInteraction() {
  const activeConversationId = useChatStore((state) => state.activeConversationId);
  const streamingMessageId = useChatStore((state) => state.streamingMessageId);
  const request = useAgentActivityStore((state) => state.pendingInput);
  const plan = useAgentActivityStore((state) => streamingMessageId === null ? undefined : state.plansByMessage[streamingMessageId]);
  const [answer, setAnswer] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setAnswer("");
    setError(null);
  }, [request?.requestId]);

  const visibleRequest = request?.conversationId === activeConversationId ? request : null;
  if (!visibleRequest && !plan) return null;

  const submit = async (value: string) => {
    const response = value.trim();
    if (!visibleRequest || !response || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      await ipc.respondToAgentInput(visibleRequest.messageId, visibleRequest.requestId, response);
      setAnswer("");
    } catch (cause) {
      setError(ipc.describeError(cause));
    } finally {
      setSubmitting(false);
    }
  };

  const dismiss = async () => {
    if (!visibleRequest || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      await ipc.cancelAgentInput(visibleRequest.messageId, visibleRequest.requestId);
    } catch (cause) {
      setError(ipc.describeError(cause));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="mx-auto w-full max-w-[var(--transcript-width)] px-5 pb-2">
      {visibleRequest ? (
        <section className="border-primary/30 bg-card rounded-lg border p-3 shadow-sm" aria-live="polite">
          <div className="flex items-start gap-2">
            <MessageCircleQuestion className="text-primary mt-0.5 size-4 shrink-0" />
            <div className="min-w-0 flex-1 space-y-2">
              <p className="text-sm font-medium">{visibleRequest.question}</p>
              {visibleRequest.options.length > 0 && (
                <div className="grid gap-1.5">
                  {visibleRequest.options.map((option) => (
                    <Button key={option.label} variant="outline" className="h-auto justify-start whitespace-normal px-3 py-2 text-left" disabled={submitting} onClick={() => void submit(option.label)}>
                      <span><span className="block text-xs font-medium">{option.label}</span><span className="text-muted-foreground block text-[11px] font-normal">{option.description}</span></span>
                    </Button>
                  ))}
                </div>
              )}
              <form className="flex gap-2" onSubmit={(event) => { event.preventDefault(); void submit(answer); }}>
                <Input value={answer} maxLength={2000} placeholder="Or type an answer…" aria-label="Answer the agent" onChange={(event) => setAnswer(event.target.value)} disabled={submitting} />
                <Button size="sm" type="submit" disabled={!answer.trim() || submitting}>{submitting ? <Loader2 className="size-3.5 animate-spin" /> : "Send"}</Button>
                <Button size="sm" type="button" variant="ghost" disabled={submitting} onClick={() => void dismiss()}>Dismiss</Button>
              </form>
              {error && <p role="alert" className="text-destructive text-xs">{error}</p>}
            </div>
          </div>
        </section>
      ) : plan ? (
        <section className="border-border bg-tool-surface rounded-lg border px-3 py-2" aria-label="Agent plan">
          {plan.explanation && <p className="text-muted-foreground mb-1.5 text-[11px]">{plan.explanation}</p>}
          <ol className="flex flex-wrap gap-x-3 gap-y-1">
            {plan.steps.map((step, index) => (
              <li key={`${index}-${step.step}`} className={cn("flex items-center gap-1 text-[11px]", step.status === "completed" ? "text-muted-foreground" : "text-foreground")}>
                {step.status === "completed" ? <Check className="text-success size-3" /> : step.status === "in_progress" ? <Loader2 className="text-primary size-3 animate-spin" /> : <Circle className="text-muted-foreground size-3" />}
                <span>{step.step}</span>
              </li>
            ))}
          </ol>
        </section>
      ) : null}
    </div>
  );
}

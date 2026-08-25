import { useEffect } from "react";
import { FolderPlus, MessagesSquare } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Composer } from "@/components/chat/Composer";
import { Transcript } from "@/components/chat/Transcript";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/store/useAppStore";
import { useActiveProject, useProjectStore } from "@/store/useProjectStore";
import { useChatStore } from "@/store/useChatStore";

/**
 * The chat column (AGENTS.md section 20, phase-2-chat-and-diff.md W5).
 *
 * Three states short of "chatting": no project, a project with no
 * conversation selected yet, and a conversation loading or empty (handled
 * inside `Transcript`) — each gets its own empty state per section 20.
 */
export function CentreColumn() {
  const project = useActiveProject();
  const settings = useAppStore((s) => s.settings);
  const keyStored = useAppStore((s) => s.keyStored);
  const importProject = useProjectStore((s) => s.importProject);
  const projectError = useProjectStore((s) => s.error);

  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const messages = useChatStore((s) => s.messages);
  const streamingMessageId = useChatStore((s) => s.streamingMessageId);
  const loadingMessages = useChatStore((s) => s.loadingMessages);
  const newConversation = useChatStore((s) => s.newConversation);
  const send = useChatStore((s) => s.send);
  const cancel = useChatStore((s) => s.cancel);

  // Switching projects invalidates whatever conversation was showing —
  // there is no cross-project conversation id to keep alive.
  useEffect(() => {
    if (!project) useChatStore.getState().clear();
  }, [project]);

  if (!project) {
    return (
      <section className="flex h-full min-w-0 flex-col">
        <EmptyState
          icon={FolderPlus}
          title="Add a project to begin"
          description="Choose a local project folder. DevLoop detects Git and your build, start, and test commands, and you confirm them before anything runs."
          action={
            <div className="flex flex-col items-center gap-2">
              <Button size="sm" onClick={() => void importProject()}>
                <FolderPlus className="size-4" strokeWidth={1.5} />
                Choose a folder…
              </Button>
              {projectError && (
                <p role="alert" className="text-destructive text-[11px]">
                  {projectError}
                </p>
              )}
            </div>
          }
        />
      </section>
    );
  }

  if (activeConversationId === null) {
    return (
      <section className="flex h-full min-w-0 flex-col">
        <EmptyState
          icon={MessagesSquare}
          title={project.name}
          description="Start a conversation to ask for a change. DevLoop proposes it as a reviewable diff — nothing is written until you click Apply."
          action={
            <Button size="sm" onClick={() => void newConversation(project.id)}>
              <MessagesSquare className="size-4" strokeWidth={1.5} />
              New conversation
            </Button>
          }
        />
      </section>
    );
  }

  const disabledReason = !keyStored
    ? "Add an API key in Settings"
    : !settings?.model
      ? "Choose a model in Settings"
      : null;

  return (
    <section className="flex h-full min-w-0 flex-col">
      <div className="min-h-0 flex-1">
        <Transcript
          messages={messages}
          streamingMessageId={streamingMessageId}
          loading={loadingMessages}
        />
      </div>

      <Composer
        model={settings?.model ?? ""}
        projectId={project.id}
        conversationId={activeConversationId}
        discoveryEnabled={project.discoveryEnabled}
        isStreaming={streamingMessageId !== null}
        disabledReason={disabledReason}
        maxRepairAttempts={settings?.guards.maxRepairAttempts}
        onSend={(content, attachedPaths) => void send(project.id, content, attachedPaths)}
        onStop={() => void cancel()}
      />
    </section>
  );
}

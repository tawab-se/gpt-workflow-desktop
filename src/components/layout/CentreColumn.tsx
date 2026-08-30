import { useEffect } from "react";
import { Check, Circle, FolderPlus, MessagesSquare } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Composer } from "@/components/chat/Composer";
import { AgentInteraction } from "@/components/chat/AgentInteraction";
import { Transcript } from "@/components/chat/Transcript";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/store/useAppStore";
import { useActiveProject, useProjectStore } from "@/store/useProjectStore";
import { useChatStore } from "@/store/useChatStore";
import { useLayoutStore } from "@/store/useLayoutStore";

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
  const importing = useProjectStore((s) => s.importing);
  const commands = useProjectStore((s) => s.commands);
  const projectError = useProjectStore((s) => s.error);
  const workspaceSwitching = useProjectStore((s) => s.workspaceSwitching);

  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const messages = useChatStore((s) => s.messages);
  const streamingMessageId = useChatStore((s) => s.streamingMessageId);
  const loadingMessages = useChatStore((s) => s.loadingMessages);
  const newConversation = useChatStore((s) => s.newConversation);
  const conversationError = useChatStore((s) => s.conversationError);
  const send = useChatStore((s) => s.send);
  const cancel = useChatStore((s) => s.cancel);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);

  useEffect(() => {
    if (!project) useChatStore.getState().clear();
  }, [project]);

  if (workspaceSwitching) {
    return <section className="text-muted-foreground grid h-full place-items-center text-sm">Loading workspace…</section>;
  }

  if (!project) {
    return (
      <section className="flex h-full min-w-0 flex-col">
        <EmptyState
          icon={FolderPlus}
          title="Add a project to begin"
          description="Choose a local project folder. DevAssist detects Git and your build, start, and test commands, and you confirm them before anything runs."
          action={
            <div className="flex flex-col items-center gap-2">
              <Button size="sm" disabled={importing} onClick={() => void importProject()}>
                <FolderPlus className="size-4" strokeWidth={1.5} />
                {importing ? "Opening folder picker…" : "Choose a folder…"}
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
    const aiReady = Boolean(keyStored && settings?.model);
    const commandsReady = commands.some((command) => command.enabled && Boolean(command.command?.trim()));
    return (
      <section className="flex h-full min-w-0 flex-col">
        <EmptyState
          icon={MessagesSquare}
          title={project.name}
          description="Start a conversation to ask for a change. DevAssist proposes it as a reviewable diff — nothing is written until you click Apply."
          action={
            <div className="w-80 space-y-3">
              <ReadinessChecklist
                aiReady={aiReady}
                commandsReady={commandsReady}
                onProvider={() => openAppSettings("provider")}
                onCommands={() => openProjectSettings(project.id, "commands")}
              />
              <Button size="sm" disabled={!aiReady} onClick={() => void newConversation(project.id)}>
                <MessagesSquare className="size-4" strokeWidth={1.5} /> New conversation
              </Button>
              {conversationError && (
                <p role="alert" className="text-destructive text-sm">
                  {conversationError} <button className="underline" onClick={() => void newConversation(project.id)}>Try again</button>
                </p>
              )}
            </div>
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

  if (!loadingMessages && messages.length === 0) {
    return (
      <section className="flex h-full min-w-0 flex-col">
        <div className="flex min-h-0 flex-1 items-center px-5 pb-16">
          <div className="mx-auto w-full max-w-[var(--transcript-width)] space-y-6">
            <div className="space-y-2 text-center">
              <h1 className="text-foreground text-2xl font-medium tracking-tight">
                What do you want to change?
              </h1>
              <p className="text-muted-foreground mx-auto max-w-xl text-sm leading-relaxed">
                DevAssist can explore {project.name}, propose a reviewable diff, and run your saved pipeline after you approve it.
              </p>
            </div>
            <Composer
              key={activeConversationId}
              variant="hero"
              projectId={project.id}
              conversationId={activeConversationId}
              discoveryEnabled={project.discoveryEnabled}
              isStreaming={streamingMessageId !== null}
              disabledReason={disabledReason}
              onSend={(content, contextPaths, attachments) => send(project.id, content, contextPaths, attachments)}
              onStop={cancel}
            />
            <p className="text-muted-foreground text-center text-[11px]">
              Nothing is written until you review the diff and click Apply.
            </p>
          </div>
        </div>
      </section>
    );
  }

  return (
    <section className="flex h-full min-w-0 flex-col">
      <div className="min-h-0 flex-1">
        <Transcript
          messages={messages}
          streamingMessageId={streamingMessageId}
          loading={loadingMessages}
        />
      </div>

      <AgentInteraction />

      <Composer
        key={activeConversationId}
        variant="docked"
        projectId={project.id}
        conversationId={activeConversationId}
        discoveryEnabled={project.discoveryEnabled}
        isStreaming={streamingMessageId !== null}
        disabledReason={disabledReason}
        onSend={(content, contextPaths, attachments) => send(project.id, content, contextPaths, attachments)}
        onStop={cancel}
      />
    </section>
  );
}

function ReadinessChecklist({
  aiReady,
  commandsReady,
  onProvider,
  onCommands,
}: {
  aiReady: boolean;
  commandsReady: boolean;
  onProvider: () => void;
  onCommands: () => void;
}) {
  const RowIcon = ({ done }: { done: boolean }) => done
    ? <Check className="text-success size-4" aria-hidden="true" />
    : <Circle className="text-muted-foreground size-4" aria-hidden="true" />;
  return (
    <div className="border-border bg-card space-y-1 rounded-lg border p-2 text-left">
      <button type="button" onClick={onProvider} className="hover:bg-muted flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm">
        <RowIcon done={aiReady} /><span className="flex-1">Connect AI provider</span><span className="text-muted-foreground">{aiReady ? "Ready" : "Set up"}</span>
      </button>
      <button type="button" onClick={onCommands} className="hover:bg-muted flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm">
        <RowIcon done={commandsReady} /><span className="flex-1">Confirm project commands</span><span className="text-muted-foreground">{commandsReady ? "Ready" : "Review"}</span>
      </button>
      <div className="flex items-center gap-2 px-2 py-1.5 text-sm"><RowIcon done={aiReady} /><span>Start chatting</span></div>
      <p className="text-muted-foreground px-2 pb-1 text-xs">App URL is optional and only enables Open App after a successful run.</p>
    </div>
  );
}

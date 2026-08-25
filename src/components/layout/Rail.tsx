import { useEffect, useState } from "react";
import { FolderPlus, MessageSquarePlus, Settings, SquareStack } from "lucide-react";

import { AddProjectDialog } from "@/components/projects/AddProjectDialog";
import { ProjectSettingsSheet } from "@/components/projects/ProjectSettingsSheet";
import { RailProjectItem } from "@/components/layout/RailProjectItem";
import { RailConversationItem } from "@/components/layout/RailConversationItem";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useProjectStore } from "@/store/useProjectStore";
import { useChatStore } from "@/store/useChatStore";

export function Rail() {
  const collapsed = useLayoutStore((s) => s.railCollapsed);
  const setSettingsOpen = useLayoutStore((s) => s.setSettingsOpen);
  const projectSettingsOpenId = useLayoutStore((s) => s.projectSettingsOpenId);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const closeProjectSettings = useLayoutStore((s) => s.closeProjectSettings);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const setActiveProjectId = useProjectStore((s) => s.setActiveProjectId);
  const [addProjectOpen, setAddProjectOpen] = useState(false);

  const conversations = useChatStore((s) => s.conversations);
  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const loadConversations = useChatStore((s) => s.loadConversations);
  const selectConversation = useChatStore((s) => s.selectConversation);
  const newConversation = useChatStore((s) => s.newConversation);

  useEffect(() => {
    if (activeProjectId !== null) void loadConversations(activeProjectId);
  }, [activeProjectId, loadConversations]);

  const settingsProject = projects.find((p) => p.id === projectSettingsOpenId) ?? null;

  return (
    <nav className="bg-background flex h-full flex-col">
      <ScrollArea className="min-h-0 flex-1">
        <div className={collapsed ? "space-y-1 px-2 py-3" : "space-y-1 p-2"}>
          <SectionLabel collapsed={collapsed} icon={SquareStack} label="Projects" />

          {projects.length === 0 ? (
            <EmptySection
              collapsed={collapsed}
              text="Add a project to begin"
            />
          ) : (
            projects.map((project) => (
              <RailProjectItem
                key={project.id}
                project={project}
                active={project.id === activeProjectId}
                collapsed={collapsed}
                onSelect={setActiveProjectId}
                onOpenSettings={(p) => openProjectSettings(p.id)}
              />
            ))
          )}

          <AddProjectButton
            collapsed={collapsed}
            onClick={() => setAddProjectOpen(true)}
          />

          <Separator className="my-2" />

          <SectionLabel collapsed={collapsed} icon={MessageSquarePlus} label="Chats" />

          {activeProjectId === null ? (
            <EmptySection collapsed={collapsed} text="Select a project first" />
          ) : conversations.length === 0 ? (
            <EmptySection collapsed={collapsed} text="No conversations yet" />
          ) : (
            conversations.map((conversation) => (
              <RailConversationItem
                key={conversation.id}
                conversation={conversation}
                active={conversation.id === activeConversationId}
                collapsed={collapsed}
                onSelect={(id) => void selectConversation(id)}
              />
            ))
          )}

          <NewConversationButton
            collapsed={collapsed}
            disabled={activeProjectId === null}
            onClick={() => {
              if (activeProjectId !== null) void newConversation(activeProjectId);
            }}
          />
        </div>
      </ScrollArea>

      <div className="border-border border-t p-2">
        {collapsed ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <Button
                variant="ghost"
                size="icon"
                className="size-8"
                aria-label="Settings"
                onClick={() => setSettingsOpen(true)}
              >
                <Settings className="size-4" strokeWidth={1.5} />
              </Button>
            </TooltipTrigger>
            <TooltipContent side="right">Settings</TooltipContent>
          </Tooltip>
        ) : (
          <Button
            variant="ghost"
            className="text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
            onClick={() => setSettingsOpen(true)}
          >
            <Settings className="size-4" strokeWidth={1.5} />
            Settings
          </Button>
        )}
      </div>

      <AddProjectDialog open={addProjectOpen} onOpenChange={setAddProjectOpen} />
      <ProjectSettingsSheet
        project={settingsProject}
        open={settingsProject !== null}
        onOpenChange={(open) => {
          if (!open) closeProjectSettings();
        }}
      />
    </nav>
  );
}

function AddProjectButton({
  collapsed,
  onClick,
}: {
  collapsed: boolean;
  onClick: () => void;
}) {
  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label="Add project"
            onClick={onClick}
            className="text-muted-foreground size-8"
          >
            <FolderPlus className="size-4" strokeWidth={1.5} />
          </Button>
        </TooltipTrigger>
        <TooltipContent side="right">Add project</TooltipContent>
      </Tooltip>
    );
  }
  return (
    <Button
      variant="ghost"
      size="sm"
      onClick={onClick}
      className="text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
    >
      <FolderPlus className="size-4" strokeWidth={1.5} />
      Add project
    </Button>
  );
}

function SectionLabel({
  collapsed,
  icon: Icon,
  label,
}: {
  collapsed: boolean;
  icon: typeof Settings;
  label: string;
}) {
  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <div className="text-muted-foreground grid h-8 w-8 place-items-center">
            <Icon className="size-4" strokeWidth={1.5} />
          </div>
        </TooltipTrigger>
        <TooltipContent side="right">{label}</TooltipContent>
      </Tooltip>
    );
  }
  return (
    <p className="text-muted-foreground px-2 pt-1 pb-1 text-[11px] tracking-wide uppercase">
      {label}
    </p>
  );
}

function EmptySection({ collapsed, text }: { collapsed: boolean; text: string }) {
  if (collapsed) return null;
  return <p className="text-muted-foreground px-2 py-1.5 text-ui">{text}</p>;
}

/** Live as of W5: creates a conversation for the active project. */
function NewConversationButton({
  collapsed,
  disabled,
  onClick,
}: {
  collapsed: boolean;
  disabled: boolean;
  onClick: () => void;
}) {
  const label = "New conversation";

  if (collapsed) {
    return (
      <Tooltip>
        <TooltipTrigger asChild>
          <span className="block">
            <Button
              variant="ghost"
              size="icon"
              disabled={disabled}
              aria-label={label}
              onClick={onClick}
              className="text-muted-foreground size-8"
            >
              <MessageSquarePlus className="size-4" strokeWidth={1.5} />
            </Button>
          </span>
        </TooltipTrigger>
        <TooltipContent side="right">{label}</TooltipContent>
      </Tooltip>
    );
  }

  return (
    <Button
      variant="ghost"
      size="sm"
      disabled={disabled}
      onClick={onClick}
      className="text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
    >
      <MessageSquarePlus className="size-4" strokeWidth={1.5} />
      {label}
    </Button>
  );
}

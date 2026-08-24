import { FolderPlus, MessageSquarePlus, Settings, SquareStack } from "lucide-react";

import { RailProjectItem } from "@/components/layout/RailProjectItem";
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

/** Phase 1 has not landed, so the two actions it owns say so rather than lie. */
const PHASE_1_HINT = "Available after projects land in Phase 1";
const PHASE_2_HINT = "Available after chat lands in Phase 2";

export function Rail() {
  const collapsed = useLayoutStore((s) => s.railCollapsed);
  const setSettingsOpen = useLayoutStore((s) => s.setSettingsOpen);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const setActiveProjectId = useProjectStore((s) => s.setActiveProjectId);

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
              />
            ))
          )}

          <RailAction
            collapsed={collapsed}
            icon={FolderPlus}
            label="Add project"
            hint={PHASE_1_HINT}
          />

          <Separator className="my-2" />

          <SectionLabel collapsed={collapsed} icon={MessageSquarePlus} label="Chats" />

          {/* Conversations arrive in Phase 2; the empty state is the whole
              section until then (section 20). */}
          <EmptySection collapsed={collapsed} text="No conversations yet" />

          <RailAction
            collapsed={collapsed}
            icon={MessageSquarePlus}
            label="New conversation"
            hint={PHASE_2_HINT}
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
    </nav>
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

/**
 * Present but inert. A button that vanishes until its phase lands hides the
 * shape of the product; one that is visibly disabled and says why does not.
 */
function RailAction({
  collapsed,
  icon: Icon,
  label,
  hint,
}: {
  collapsed: boolean;
  icon: typeof Settings;
  label: string;
  hint: string;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        {/* A disabled button swallows pointer events, so the tooltip hangs off
            a wrapper rather than the control. */}
        <span className="block">
          <Button
            variant="ghost"
            size={collapsed ? "icon" : "sm"}
            disabled
            title={hint}
            aria-label={label}
            className={
              collapsed
                ? "text-muted-foreground size-8"
                : "text-muted-foreground h-8 w-full justify-start px-2 text-ui font-normal"
            }
          >
            <Icon className="size-4" strokeWidth={1.5} />
            {!collapsed && label}
          </Button>
        </span>
      </TooltipTrigger>
      <TooltipContent side="right">{hint}</TooltipContent>
    </Tooltip>
  );
}

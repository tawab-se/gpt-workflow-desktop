import { useEffect } from "react";
import { AppWindow, ChevronDown, ChevronRight, ExternalLink, PanelLeft, PanelRight, Settings, Sparkles } from "lucide-react";

import { ThemeToggle } from "@/components/layout/ThemeToggle";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useAppReachable } from "@/hooks/useAppReachable";
import * as ipc from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";
import { useChatStore } from "@/store/useChatStore";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useActiveProject } from "@/store/useProjectStore";
import { useRunStore } from "@/store/useRunStore";

/** Compact task bar: real workspace title, live run state, and global actions. */
export function TopBar() {
  const railCollapsed = useLayoutStore((s) => s.railCollapsed);
  const toggleRail = useLayoutStore((s) => s.toggleRail);
  const panelOpen = useLayoutStore((s) => s.panelOpen);
  const togglePanel = useLayoutStore((s) => s.togglePanel);
  const canvasOpen = useLayoutStore((s) => s.canvasOpen);
  const toggleCanvas = useLayoutStore((s) => s.toggleCanvas);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const openProjectSettings = useLayoutStore((s) => s.openProjectSettings);
  const model = useAppStore((s) => s.settings?.model ?? "");
  const project = useActiveProject();
  const activeConversationId = useChatStore((s) => s.activeConversationId);
  const conversationTitle = useChatStore(
    (s) => s.conversations.find((item) => item.id === activeConversationId)?.title ?? null,
  );
  const runs = useRunStore((s) => s.runs);
  const runsProjectId = useRunStore((s) => s.projectId);
  const loadRuns = useRunStore((s) => s.loadRuns);
  const selectRun = useRunStore((s) => s.selectRun);

  useEffect(() => {
    if (project) void loadRuns(project.id);
  }, [project, loadRuns]);

  const projectRuns = runsProjectId === project?.id ? runs : [];
  const activeRun = projectRuns.find(({ run }) => run.status === "running")?.run;
  const activeRunItem = projectRuns.find(({ run }) => run.status === "running");
  const activeStep = activeRunItem?.steps.find((step) => step.status === "running");
  const appUrl = project?.appUrl?.trim() ?? "";
  // A succeeded run is not enough on its own: it stays true after the user
  // stops the server, and the button then sent the browser to a
  // connection-refused page.
  const appReachable = useAppReachable(appUrl);
  const canOpenApp = Boolean(appUrl) && appReachable;

  return (
    <header className="border-border bg-background flex h-11 shrink-0 items-center gap-2 border-b px-2">
      <IconButton
        icon={PanelLeft}
        label={railCollapsed ? "Show the sidebar" : "Hide the sidebar"}
        hint="Ctrl+B"
        onClick={toggleRail}
      />

      <nav className="flex min-w-0 items-center gap-1.5 text-ui">
        <button
          type="button"
          disabled={!project}
          onClick={() => project && openProjectSettings(project.id)}
          className="text-foreground flex min-w-0 items-center gap-1 truncate font-medium enabled:hover:underline"
          title={project ? "Project settings" : undefined}
        >
          <span className="truncate">{project?.name ?? "DevAssist"}</span>
          {project && <ChevronDown className="size-3 shrink-0" aria-hidden="true" />}
        </button>
        {conversationTitle && (
          <>
            <ChevronRight className="text-muted-foreground size-3.5 shrink-0" strokeWidth={1.5} />
            <span className="text-muted-foreground max-w-[36vw] truncate">{conversationTitle}</span>
          </>
        )}
      </nav>

      <div className="ml-auto flex shrink-0 items-center gap-1">
        {model && (
          <span className="text-muted-foreground mr-1 hidden max-w-40 items-center gap-1.5 truncate font-mono text-[11px] lg:flex" title={model}>
            <Sparkles className="size-3 shrink-0" strokeWidth={1.5} />
            <span className="truncate">{model}</span>
          </span>
        )}
        {activeRun && (
          <button
            type="button"
            onClick={() => {
              useLayoutStore.getState().openInspector("runs");
              selectRun(activeRun.id);
            }}
            className="text-muted-foreground hover:text-foreground mr-1 flex items-center gap-1.5 text-[11px]"
          >
            <span className="bg-primary size-1.5 animate-pulse rounded-full" />
            {activeStep ? `${activeStep.stage} · run #${activeRun.id}` : `Run #${activeRun.id} in progress`}
          </button>
        )}

        <IconButton
          icon={AppWindow}
          label={canvasOpen ? "Close the preview" : "Open the preview"}
          hint="Ctrl+E"
          onClick={toggleCanvas}
        />

        {/* The in-app preview is the everyday view; the real browser is the
            deliberate final check, so this is secondary to it. */}
        <Button
          size="sm"
          variant="outline"
          disabled={!canOpenApp}
          title={canOpenApp ? appUrl : "Start the app to open it in a browser"}
          className="h-7"
          onClick={() => void ipc.openAppUrl(appUrl)}
        >
          <ExternalLink className="size-3.5" strokeWidth={1.5} />
          Open in browser
        </Button>

        <ThemeToggle />

        <IconButton
          icon={PanelRight}
          label={panelOpen ? "Hide the inspector" : "Show the inspector"}
          hint="Ctrl+."
          onClick={togglePanel}
        />
        <IconButton
          icon={Settings}
          label="App settings"
          hint="Ctrl+,"
          onClick={() => openAppSettings()}
        />
      </div>
    </header>
  );
}

function IconButton({
  icon: Icon,
  label,
  hint,
  onClick,
}: {
  icon: typeof Settings;
  label: string;
  hint: string;
  onClick: () => void;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className="text-muted-foreground hover:text-foreground size-7 shrink-0"
          aria-label={label}
          onClick={onClick}
        >
          <Icon className="size-4" strokeWidth={1.5} />
        </Button>
      </TooltipTrigger>
      <TooltipContent>
        {label} <span className="text-muted-foreground">{hint}</span>
      </TooltipContent>
    </Tooltip>
  );
}

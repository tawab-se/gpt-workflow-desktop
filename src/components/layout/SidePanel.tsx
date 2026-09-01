import { Activity, Clock, FileCode2, Gauge, History, Maximize2, Minimize2, ScrollText, X } from "lucide-react";

import { ActivityPanel } from "@/components/chat/ActivityPanel";
import { DiffPanel } from "@/components/diff/DiffPanel";
import { LogsTab } from "@/components/logs/LogsTab";
import { RunsTab } from "@/components/runs/RunsTab";
import { TimelinePanel } from "@/components/timeline/TimelinePanel";
import { IconButton } from "@/components/ui/icon-button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import {
  AVAILABLE_PANEL_TABS,
  useLayoutStore,
  type PanelTab,
} from "@/store/useLayoutStore";

const TAB_META = {
  activity: { label: "Activity", icon: Activity },
  diff: { label: "Review diff", icon: FileCode2 },
  history: { label: "History", icon: Clock },
  // Kept because `PanelTab` still carries `usage` for a setting saved before
  // it moved to the settings window. No tab renders it.
  usage: { label: "Usage", icon: Gauge },
  runs: { label: "Runs", icon: History },
  logs: { label: "Logs", icon: ScrollText },
} satisfies Record<PanelTab, { label: string; icon: typeof Activity }>;

/** The right-hand review inspector, with a transient wide mode for code-heavy views. */
export function SidePanel() {
  const panelTab = useLayoutStore((s) => s.panelTab);
  const setPanelTab = useLayoutStore((s) => s.setPanelTab);
  const expanded = useLayoutStore((s) => s.inspectorExpanded);
  const toggleExpanded = useLayoutStore((s) => s.toggleInspectorExpanded);
  const closeInspector = useLayoutStore((s) => s.closeInspector);

  return (
    <Tabs
      value={panelTab}
      onValueChange={(value) => setPanelTab(value as PanelTab)}
      className="bg-background h-full min-w-0"
    >
      <div className="bg-inspector-toolbar border-border flex h-11 shrink-0 items-center border-b px-3">
        <div>
          <p className="text-foreground text-ui font-medium">Inspector</p>
          <p className="text-muted-foreground text-xs">{TAB_META[panelTab].label}</p>
        </div>
        <div className="ml-auto flex items-center gap-0.5">
          <IconButton
            icon={expanded ? Minimize2 : Maximize2}
            label={expanded ? "Restore inspector" : "Expand inspector"}
            iconClassName="size-3.5"
            onClick={toggleExpanded}
          />
          <IconButton
            icon={X}
            label="Close inspector"
            iconClassName="size-3.5"
            onClick={closeInspector}
          />
        </div>
      </div>

      <TabsList className="h-10 w-full justify-start gap-1 overflow-x-auto px-2">
        {AVAILABLE_PANEL_TABS.map((tab) => {
          const Icon = TAB_META[tab].icon;
          return (
            <TabsTrigger key={tab} value={tab} className="min-w-0 gap-1.5 px-2">
              <Icon className="size-3.5" strokeWidth={1.5} />
              <span className="hidden min-[1320px]:inline">{TAB_META[tab].label}</span>
            </TabsTrigger>
          );
        })}
      </TabsList>

      <TabsContent value="activity">
        <ActivityPanel />
      </TabsContent>
      <TabsContent value="diff">
        <DiffPanel />
      </TabsContent>
      <TabsContent value="history">
        <TimelinePanel />
      </TabsContent>
      {import.meta.env.DEV && (
        <TabsContent value="runs">
          <RunsTab />
        </TabsContent>
      )}
      {import.meta.env.DEV && (
        <TabsContent value="logs">
          <LogsTab />
        </TabsContent>
      )}
    </Tabs>
  );
}

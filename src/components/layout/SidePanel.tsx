import { FilesTab } from "@/components/context/FilesTab";
import { DiffPanel } from "@/components/diff/DiffPanel";
import { LogsTab } from "@/components/logs/LogsTab";
import { RunsTab } from "@/components/runs/RunsTab";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useChatStore } from "@/store/useChatStore";
import { useLayoutStore, type PanelTab } from "@/store/useLayoutStore";

/**
 * The collapsible right panel of AGENTS.md section 20. Its four tabs are
 * fixed: Files, Diff, Runs, Logs.
 *
 * All four are live: Files (Phases 2, 6), Diff (Phases 2, 3), Runs (Phases
 * 4, 5), and Logs (Phases 0, 7). Each owns its empty, loading, and error
 * states.
 */
export function SidePanel() {
  const panelTab = useLayoutStore((s) => s.panelTab);
  const setPanelTab = useLayoutStore((s) => s.setPanelTab);

  // `context_selections` rows are keyed to the user message that triggered
  // resolution (`send_message`'s `user_message.id`), so "Last sent" reads
  // the most recent `user` row, not the assistant reply it produced.
  const latestUserMessageId = useChatStore((s) => {
    for (let i = s.messages.length - 1; i >= 0; i -= 1) {
      if (s.messages[i].role === "user") return s.messages[i].id;
    }
    return undefined;
  });

  return (
    <Tabs
      value={panelTab}
      onValueChange={(value) => setPanelTab(value as PanelTab)}
      className="h-full min-w-0"
    >
      <TabsList>
        <TabsTrigger value="files">Files</TabsTrigger>
        <TabsTrigger value="diff">Diff</TabsTrigger>
        <TabsTrigger value="runs">Runs</TabsTrigger>
        <TabsTrigger value="logs">Logs</TabsTrigger>
      </TabsList>

      <TabsContent value="files">
        <FilesTab latestMessageId={latestUserMessageId} />
      </TabsContent>

      <TabsContent value="diff">
        <DiffPanel />
      </TabsContent>

      <TabsContent value="runs">
        <RunsTab />
      </TabsContent>

      <TabsContent value="logs">
        <LogsTab />
      </TabsContent>
    </Tabs>
  );
}

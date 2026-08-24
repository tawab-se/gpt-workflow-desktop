import { FolderPlus, MessageSquare } from "lucide-react";

import { EmptyState } from "@/components/layout/EmptyState";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { useAppStore } from "@/store/useAppStore";
import { useActiveProject } from "@/store/useProjectStore";

/**
 * Where the transcript goes (AGENTS.md section 20). Until Phase 2 it is one
 * empty state and a disabled composer, which is the honest rendering of a
 * chat column with no provider behind it.
 */
export function CentreColumn() {
  const project = useActiveProject();
  const appInfo = useAppStore((s) => s.appInfo);
  const launchCount = useAppStore((s) => s.launchCount);

  return (
    <section className="flex h-full min-w-0 flex-col">
      <div className="min-h-0 flex-1">
        {project ? (
          <EmptyState
            icon={MessageSquare}
            title={project.name}
            description="Ask for a change and DevLoop will propose it as a reviewable diff. Nothing is written until you click Apply."
          />
        ) : (
          <EmptyState
            icon={FolderPlus}
            title="Add a project to begin"
            description="DevLoop works against a local project directory. Point it at one and the chat, the diff, and the run loop all follow."
            action={
              <Button
                size="sm"
                disabled
                title="Available after projects land in Phase 1"
              >
                <FolderPlus className="size-4" strokeWidth={1.5} />
                Add project
              </Button>
            }
          />
        )}
      </div>

      <div className="border-border shrink-0 border-t p-3">
        <div className="mx-auto max-w-3xl space-y-2">
          <Textarea
            disabled
            rows={3}
            placeholder="Chat arrives with the provider in Phase 2"
            aria-label="Message"
          />
          {/* The Phase 0 round-trip still has somewhere to show itself: the
              version and launch count come from `get_app_info` and
              `get_launch_count`, so a broken IPC bridge is visible here
              without opening Settings. */}
          <p className="text-muted-foreground text-center font-mono text-[11px]">
            {appInfo ? `${appInfo.name} v${appInfo.version}` : "DevLoop"}
            {" · "}
            {launchCount === null ? "—" : `${launchCount} launches`}
          </p>
        </div>
      </div>
    </section>
  );
}

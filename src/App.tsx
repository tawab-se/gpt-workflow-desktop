import { useEffect, useRef } from "react";

import { AppShell } from "@/components/layout/AppShell";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/store/useAppStore";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useProjectStore } from "@/store/useProjectStore";

/**
 * Load the app store, then render the shell.
 *
 * The shell itself is `components/layout/AppShell`. Everything App does is the
 * one thing that has to happen before there is anything to render: read the
 * backend's state, and seed the layout from the `ui` settings group so the
 * window comes back the way it was left.
 */
function App() {
  const phase = useAppStore((s) => s.phase);
  const error = useAppStore((s) => s.error);
  const settings = useAppStore((s) => s.settings);
  const load = useAppStore((s) => s.load);
  const loadProjects = useProjectStore((s) => s.load);
  const projectsLoading = useProjectStore((s) => s.loading);
  const hydrate = useLayoutStore((s) => s.hydrate);

  const hydrated = useRef(false);

  useEffect(() => {
    void load();
    void loadProjects();
  }, [load, loadProjects]);

  // Once, on the first settings we see. Later saves come from the layout store
  // itself; re-hydrating from them would fight whatever the user is dragging.
  useEffect(() => {
    if (!settings || hydrated.current) return;
    hydrated.current = true;
    hydrate(settings.ui);
  }, [settings, hydrate]);

  if (phase === "loading" || projectsLoading) {
    return (
      <div className="bg-background text-muted-foreground grid h-full place-items-center text-ui">
        Loading…
      </div>
    );
  }

  if (phase === "error") {
    return (
      <div className="bg-background grid h-full place-items-center px-6">
        <div className="max-w-md space-y-3 text-center">
          <p className="text-foreground font-medium">
            DevAssist could not start cleanly
          </p>
          <p className="text-muted-foreground text-ui">{error}</p>
          <Button size="sm" onClick={() => void load()}>
            Try again
          </Button>
        </div>
      </div>
    );
  }

  return <AppShell />;
}

export default App;

import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { Project, ProjectCommand } from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";

export type { Project };

interface ProjectState {
  projects: Project[];
  activeProjectId: number | null;
  /** Commands for the active project only — the rail never needs anyone else's. */
  commands: ProjectCommand[];
  loading: boolean;
  error: string | null;

  load: () => Promise<void>;
  create: (input: {
    rootPath: string;
    name: string;
    initGit: boolean;
  }) => Promise<Project | null>;
  update: (input: {
    id: number;
    name: string;
    appUrl: string | null;
    instructions: string;
    discoveryEnabled: boolean;
  }) => Promise<boolean>;
  archive: (id: number) => Promise<boolean>;
  setActiveProjectId: (id: number | null) => void;
  saveCommands: (id: number, commands: ProjectCommand[]) => Promise<boolean>;
}

/**
 * The Phase 1 project registry: `list_projects` on load, and every mutation
 * re-reads the affected project's commands so the rail and the settings sheet
 * never disagree with the backend (AGENTS.md section 6: the Store is the
 * single source of truth for anything surviving a restart).
 */
export const useProjectStore = create<ProjectState>()((set, get) => ({
  projects: [],
  activeProjectId: null,
  commands: [],
  loading: false,
  error: null,

  load: async () => {
    set({ loading: true, error: null });
    try {
      const [projects, settings] = await Promise.all([
        ipc.listProjects(),
        ipc.getSettings(),
      ]);

      // The persisted active id might name an archived or deleted project;
      // falling back to the first project keeps the rail from selecting
      // nothing when the id it remembers is no longer valid.
      const persisted = settings.activeProjectId;
      const activeProjectId =
        persisted !== null && projects.some((p) => p.id === persisted)
          ? persisted
          : (projects[0]?.id ?? null);

      const commands = activeProjectId
        ? await ipc.getProjectCommands(activeProjectId)
        : [];

      set({ projects, activeProjectId, commands, loading: false });
    } catch (e) {
      set({ loading: false, error: ipc.describeError(e) });
    }
  },

  create: async (input) => {
    set({ error: null });
    try {
      const project = await ipc.createProject(input);
      set((s) => ({ projects: [project, ...s.projects] }));
      get().setActiveProjectId(project.id);
      return project;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return null;
    }
  },

  update: async (input) => {
    set({ error: null });
    try {
      const updated = await ipc.updateProject(input);
      set((s) => ({
        projects: s.projects.map((p) => (p.id === updated.id ? updated : p)),
      }));
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  archive: async (id) => {
    set({ error: null });
    try {
      await ipc.archiveProject(id);
      set((s) => {
        const projects = s.projects.filter((p) => p.id !== id);
        const activeProjectId =
          s.activeProjectId === id ? (projects[0]?.id ?? null) : s.activeProjectId;
        return { projects, activeProjectId };
      });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  // Fire-and-forget by design: switching projects must feel instant, and a
  // failed "which project was last open" write is not worth blocking on.
  setActiveProjectId: (id) => {
    set({ activeProjectId: id, commands: [] });
    if (id === null) return;

    const settings = useAppStore.getState().settings;
    if (settings) {
      void useAppStore
        .getState()
        .saveSettings({ ...settings, activeProjectId: id });
    }

    void ipc
      .getProjectCommands(id)
      .then((commands) => {
        if (get().activeProjectId === id) set({ commands });
      })
      .catch((e) => set({ error: ipc.describeError(e) }));
  },

  saveCommands: async (id, commands) => {
    set({ error: null });
    try {
      const saved = await ipc.updateProjectCommands(id, commands);
      if (get().activeProjectId === id) set({ commands: saved });
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },
}));

/** The active project, or null. A selector so the rail and top bar agree. */
export function useActiveProject(): Project | null {
  return useProjectStore(
    (s) => s.projects.find((p) => p.id === s.activeProjectId) ?? null,
  );
}

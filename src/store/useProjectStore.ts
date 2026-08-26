import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { Project, ProjectCommand } from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";
import { useLayoutStore } from "@/store/useLayoutStore";

export type { Project };

/** The folder's own name, for the project's default name (U2). */
function basename(path: string): string {
  const normalised = path.replace(/[/\\]+$/, "");
  const segments = normalised.split(/[/\\]/);
  return segments[segments.length - 1] || path;
}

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
  archiveMany: (ids: number[]) => Promise<boolean>;
  setActiveProjectId: (id: number | null) => void;
  saveCommands: (id: number, commands: ProjectCommand[]) => Promise<boolean>;
  /**
   * One-click import (UX change U2): OS folder picker → inspect → create →
   * select → Project Settings opens on Commands with the detected commands
   * pre-filled. Nothing is saved to `project_commands` until the user clicks
   * Save (AGENTS.md §7). A cancelled picker is a no-op.
   */
  importProject: () => Promise<Project | null>;
  /** §7's `git init` with consent, after import (U3). */
  initGit: (id: number) => Promise<boolean>;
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

  importProject: async () => {
    set({ error: null });
    try {
      const picked = await ipc.pickProjectFolder();
      if (!picked) return null;
      const inspection = await ipc.inspectProjectFolder(picked);
      const project = await ipc.createProject({
        rootPath: picked,
        name: basename(picked),
        initGit: false,
      });
      set((s) => ({ projects: [project, ...s.projects] }));
      get().setActiveProjectId(project.id);
      useLayoutStore
        .getState()
        .openProjectSettings(
          project.id,
          inspection.isGit ? "commands" : "general",
          inspection.commands,
        );
      return project;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return null;
    }
  },

  initGit: async (id) => {
    set({ error: null });
    try {
      const updated = await ipc.initProjectGit(id);
      set((s) => ({
        projects: s.projects.map((p) => (p.id === updated.id ? updated : p)),
      }));
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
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

  // Same reversible archive as `archive`, run over every selected id — one
  // failure still leaves the others removed rather than rolling everything
  // back, since a bulk delete is a set of independent actions, not a
  // transaction.
  archiveMany: async (ids) => {
    set({ error: null });
    const results = await Promise.allSettled(ids.map((id) => ipc.archiveProject(id)));
    const archivedIds = new Set(
      ids.filter((_, i) => results[i]?.status === "fulfilled"),
    );
    set((s) => {
      const projects = s.projects.filter((p) => !archivedIds.has(p.id));
      const activeProjectId =
        s.activeProjectId !== null && archivedIds.has(s.activeProjectId)
          ? (projects[0]?.id ?? null)
          : s.activeProjectId;
      return { projects, activeProjectId };
    });
    const failed = results.find((r) => r.status === "rejected");
    if (failed && failed.status === "rejected") {
      set({ error: ipc.describeError(failed.reason) });
      return false;
    }
    return true;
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

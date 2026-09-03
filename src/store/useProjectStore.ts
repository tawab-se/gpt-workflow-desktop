import { create } from "zustand";

import * as ipc from "@/lib/ipc";
import type { FolderInspection, Project, ProjectCommand } from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";
import { useAgentActivityStore } from "@/store/useAgentActivityStore";
import { useChangesetStore } from "@/store/useChangesetStore";
import { useChatStore } from "@/store/useChatStore";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore } from "@/store/useLayoutStore";
import { useRunStore } from "@/store/useRunStore";
import { useTimelineStore } from "@/store/useTimelineStore";

export type { Project };

export interface PendingProjectImport {
  rootPath: string;
  name: string;
  inspection: FolderInspection;
}

/** The folder's own name, for the project's default name (U2). */
function basename(path: string): string {
  const normalised = path.replace(/[/\\]+$/, "");
  const segments = normalised.split(/[/\\]/);
  return segments[segments.length - 1] || path;
}

interface ProjectState {
  projects: Project[];
  archivedProjects: Project[];
  activeProjectId: number | null;
  /** Commands for the active project only — the rail never needs anyone else's. */
  commands: ProjectCommand[];
  loading: boolean;
  workspaceSwitching: boolean;
  importing: boolean;
  pendingImport: PendingProjectImport | null;
  importStatus: string | null;
  lastArchivedProject: Project | null;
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
  restoreArchived: (id: number) => Promise<boolean>;
  setActiveProjectId: (id: number | null) => void;
  saveCommands: (id: number, commands: ProjectCommand[]) => Promise<boolean>;
  /**
   * One-click import (UX change U2): OS folder picker → inspect → create →
   * select → Project Settings opens on Commands with the detected commands
   * pre-filled. Nothing is saved to `project_commands` until the user clicks
   * Save (AGENTS.md §7). A cancelled picker is a no-op.
   */
  importProject: () => Promise<Project | null>;
  confirmImport: () => Promise<Project | null>;
  cancelImport: () => void;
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
  archivedProjects: [],
  activeProjectId: null,
  commands: [],
  loading: false,
  workspaceSwitching: false,
  importing: false,
  pendingImport: null,
  importStatus: null,
  lastArchivedProject: null,
  error: null,

  load: async () => {
    set({ loading: true, error: null });
    try {
      const [projects, archivedProjects, settings] = await Promise.all([
        ipc.listProjects(),
        ipc.listArchivedProjects(),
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

      useChatStore.getState().resetForProject(activeProjectId);
      // On a cold start too, not only on a switch: a changeset card reads its
      // timeline position from here, so without this the cards would show no
      // undo control until the user changed project.
      if (activeProjectId !== null) {
        void useTimelineStore.getState().load(activeProjectId);
      } else {
        useTimelineStore.getState().clear();
      }
      useContextStore.getState().clear();
      useChangesetStore.getState().clear();
      useRunStore.getState().clear();
      useAgentActivityStore.getState().clear();
      set({ projects, archivedProjects, activeProjectId, commands, loading: false, workspaceSwitching: false });
    } catch (e) {
      set({ loading: false, workspaceSwitching: false, error: ipc.describeError(e) });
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
    if (get().importing) return null;
    set({ error: null, importStatus: null, importing: true });
    try {
      const picked = await ipc.pickProjectFolder();
      if (!picked) {
        set({ importing: false });
        return null;
      }
      const inspection = await ipc.inspectProjectFolder(picked);
      set({
        importing: false,
        pendingImport: { rootPath: picked, name: basename(picked), inspection },
      });
      return null;
    } catch (e) {
      set({ error: ipc.describeError(e), importing: false });
      return null;
    }
  },

  confirmImport: async () => {
    const pending = get().pendingImport;
    if (!pending || get().importing) return null;
    set({ error: null, importing: true });
    try {
      const created = await ipc.createProject({
        rootPath: pending.rootPath,
        name: pending.name,
        initGit: false,
      });
      // A folder that was archived comes back restored, with everything it
      // already had. Its own app URL is the one the user or a previous run
      // settled on, so the freshly detected default must not overwrite it.
      const restored = get().archivedProjects.some((p) => p.id === created.id);

      // The stack's own address, so the field is right for the common case and
      // the user only edits it to choose a different port. Failing to set it
      // is not worth failing the import over: the field stays blank and the
      // first run fills it from what the server reports.
      let project = created;
      if (pending.inspection.appUrl && !created.appUrl?.trim()) {
        const updated = await ipc
          .updateProject({
            id: created.id,
            name: created.name,
            appUrl: pending.inspection.appUrl,
            instructions: created.instructions,
            discoveryEnabled: created.discoveryEnabled,
          })
          .catch(() => null);
        if (updated) project = updated;
      }
      set((s) => ({
        // Replace rather than prepend: a restored project may already be in
        // the list, and adding it again would show the same folder twice.
        projects: [project, ...s.projects.filter((p) => p.id !== project.id)],
        // And it is no longer archived, so it must leave that list too.
        archivedProjects: s.archivedProjects.filter((p) => p.id !== project.id),
        pendingImport: null,
        importing: false,
        importStatus: restored
          ? `Project “${project.name}” restored.`
          : `Project “${project.name}” added.`,
      }));
      get().setActiveProjectId(project.id);
      // A restored project keeps the commands it was archived with, so the
      // settings sheet is not opened over it with freshly detected
      // suggestions — that would offer to replace configuration the user
      // already settled, for a project they are simply returning to.
      if (!restored) {
        useLayoutStore
          .getState()
          .openProjectSettings(
            project.id,
            pending.inspection.isGit ? "commands" : "general",
            pending.inspection.commands,
          );
      }
      return project;
    } catch (e) {
      set({ error: ipc.describeError(e), importing: false });
      return null;
    }
  },

  cancelImport: () => set({ pendingImport: null, importing: false }),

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
      const switching = get().activeProjectId === id;
      const nextId = get().projects.find((project) => project.id !== id)?.id ?? null;
      set((s) => {
        const archived = s.projects.find((p) => p.id === id);
        const projects = s.projects.filter((p) => p.id !== id);
        const activeProjectId = switching ? null : s.activeProjectId;
        return {
          projects,
          activeProjectId,
          archivedProjects: archived
            ? [{ ...archived, archived: true }, ...s.archivedProjects]
            : s.archivedProjects,
          // Archiving is silent: the row leaves the rail and nothing is
          // announced. `lastArchivedProject` is still tracked so a caller
          // that wants to offer an undo can, but the rail does not.
          importStatus: s.importStatus,
          lastArchivedProject: archived ?? null,
        };
      });
      if (switching) get().setActiveProjectId(nextId);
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

  restoreArchived: async (id) => {
    set({ error: null });
    try {
      const project = await ipc.restoreProject(id);
      set((s) => ({
        projects: [project, ...s.projects],
        archivedProjects: s.archivedProjects.filter((item) => item.id !== id),
        importStatus: `Project “${project.name}” restored.`,
        lastArchivedProject: null,
      }));
      return true;
    } catch (e) {
      set({ error: ipc.describeError(e) });
      return false;
    }
  },

  // Fire-and-forget by design: switching projects must feel instant, and a
  // failed "which project was last open" write is not worth blocking on.
  setActiveProjectId: (id) => {
    const leaving = get().activeProjectId;
    if (leaving === id) return;
    // A dev server belongs to the project that is open. Leaving one running
    // holds its port, so the next project's server either moves or fails to
    // bind — and nobody is watching a preview of a project they switched away
    // from. Only a server this app started is stopped; one started in a
    // terminal is not ours to kill, and `stop_project` reports that by
    // stopping nothing.
    if (leaving !== null) void ipc.stopProject(leaving).catch(() => {});
    set({ activeProjectId: id, commands: [], workspaceSwitching: id !== null, error: null });
    useChatStore.getState().resetForProject(id);
    if (id !== null) void useTimelineStore.getState().load(id);
    else useTimelineStore.getState().clear();
    useContextStore.getState().clear();
    useChangesetStore.getState().clear();
    useRunStore.getState().clear();
    useAgentActivityStore.getState().clear();
    if (id === null) {
      set({ workspaceSwitching: false });
      return;
    }

    const settings = useAppStore.getState().settings;
    if (settings) {
      void useAppStore
        .getState()
        .saveSettings({ ...settings, activeProjectId: id });
    }

    void ipc
      .getProjectCommands(id)
      .then((commands) => {
        if (get().activeProjectId === id) set({ commands, workspaceSwitching: false });
      })
      .catch((e) => {
        if (get().activeProjectId === id) {
          set({ error: ipc.describeError(e), workspaceSwitching: false });
        }
      });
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

// A start command reports the address it actually bound to, and the backend
// has already saved it. Mirror it here so the preview and the project settings
// follow the running server without a reload. Registered once at module scope,
// like the other run listeners.
void ipc.onAppUrlDetected(({ projectId, appUrl }) => {
  const apply = (list: Project[]) =>
    list.map((p) => (p.id === projectId ? { ...p, appUrl } : p));
  const state = useProjectStore.getState();
  if (!state.projects.some((p) => p.id === projectId)) return;
  useProjectStore.setState({ projects: apply(state.projects) });
});

// An apply can be the write that first reveals a project's stack — the agent
// scaffolding into an empty folder — and the backend fills in the commands
// that were still blank. Re-read them so the Start button and the settings
// sheet stop saying there is nothing to run. Only the active project's
// commands are held here, so anyone else's event needs no work.
void ipc.onProjectCommandsDetected(({ projectId }) => {
  if (useProjectStore.getState().activeProjectId !== projectId) return;
  void ipc
    .getProjectCommands(projectId)
    .then((commands) => {
      if (useProjectStore.getState().activeProjectId === projectId) {
        useProjectStore.setState({ commands });
      }
    })
    .catch(() => {});
});

/** The active project, or null. A selector so the rail and top bar agree. */
export function useActiveProject(): Project | null {
  return useProjectStore(
    (s) => s.projects.find((p) => p.id === s.activeProjectId) ?? null,
  );
}

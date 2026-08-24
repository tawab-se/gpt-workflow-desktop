import { create } from "zustand";

/**
 * Placeholder for the Phase 1 project registry.
 *
 * The app shell was built ahead of Phase 1 at the client's request, so the
 * rail needs something of the right shape to render against. This holds the
 * type and an empty list and nothing else — no IPC, no loading, no CRUD. Phase
 * 1 fills it in from `list_projects`; until then the rail shows its empty
 * state, which section 20 requires anyway.
 */

/** Mirrors the `projects` row of AGENTS.md section 6, as far as the rail needs. */
export interface Project {
  id: number;
  name: string;
  rootPath: string;
}

interface ProjectState {
  projects: Project[];
  activeProjectId: number | null;
  setActiveProjectId: (id: number | null) => void;
}

export const useProjectStore = create<ProjectState>()((set) => ({
  projects: [],
  activeProjectId: null,
  setActiveProjectId: (activeProjectId) => set({ activeProjectId }),
}));

/** The active project, or null. A selector so the rail and top bar agree. */
export function useActiveProject(): Project | null {
  return useProjectStore(
    (s) => s.projects.find((p) => p.id === s.activeProjectId) ?? null,
  );
}

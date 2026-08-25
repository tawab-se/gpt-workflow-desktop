import { create } from "zustand";

import {
  LAYOUT_PERSIST_DEBOUNCE_MS,
  PANEL_WIDTH_DEFAULT,
  RAIL_WIDTH_DEFAULT,
} from "@/lib/constants";
import type { UiSettings } from "@/lib/ipc";
import { useAppStore } from "@/store/useAppStore";

/**
 * Chrome state: which columns are showing, how wide, which panel tab.
 *
 * SQLite is the source of truth for anything that survives a restart
 * (AGENTS.md section 6), so this is not `localStorage`. Writes are debounced
 * because a drag produces one change per pointer move.
 */

/** Section 20 fixes these four, in this order. Ctrl+1–4 indexes into it. */
export const PANEL_TABS = ["files", "diff", "runs", "logs"] as const;
export type PanelTab = (typeof PANEL_TABS)[number];

export function isPanelTab(value: string): value is PanelTab {
  return (PANEL_TABS as readonly string[]).includes(value);
}

interface LayoutState {
  railCollapsed: boolean;
  panelOpen: boolean;
  panelTab: PanelTab;
  railWidth: number;
  panelWidth: number;
  /** Settings dialog visibility, here because three call sites open it. */
  settingsOpen: boolean;
  /** The project settings sheet's target — null means closed. Opened from
   *  both the rail's project menu and the top bar breadcrumb (W7). */
  projectSettingsOpenId: number | null;

  hydrate: (ui: UiSettings) => void;
  toggleRail: () => void;
  togglePanel: () => void;
  setPanelTab: (tab: PanelTab) => void;
  setWidths: (railWidth: number, panelWidth: number) => void;
  setSettingsOpen: (open: boolean) => void;
  openProjectSettings: (id: number) => void;
  closeProjectSettings: () => void;
}

let persistTimer: ReturnType<typeof setTimeout> | undefined;

/**
 * Send the whole `Settings` struct back, with the provider half untouched.
 * `update_settings` takes one object; splitting it into a second command would
 * put the two halves out of step the first time one write failed.
 */
function persist(ui: UiSettings) {
  clearTimeout(persistTimer);
  persistTimer = setTimeout(() => {
    const settings = useAppStore.getState().settings;
    if (!settings) return;
    void useAppStore.getState().saveSettings({ ...settings, ui });
  }, LAYOUT_PERSIST_DEBOUNCE_MS);
}

function snapshot(state: LayoutState): UiSettings {
  return {
    railCollapsed: state.railCollapsed,
    panelOpen: state.panelOpen,
    panelTab: state.panelTab,
    railWidth: state.railWidth,
    panelWidth: state.panelWidth,
  };
}

export const useLayoutStore = create<LayoutState>()((set, get) => {
  /** Apply a change and schedule the write. One place, so none is missed. */
  const update = (patch: Partial<LayoutState>) => {
    set(patch);
    persist(snapshot(get()));
  };

  return {
    railCollapsed: false,
    panelOpen: true,
    panelTab: PANEL_TABS[0],
    railWidth: RAIL_WIDTH_DEFAULT,
    panelWidth: PANEL_WIDTH_DEFAULT,
    settingsOpen: false,
    projectSettingsOpenId: null,

    // Seeded from the backend on load. Deliberately not a write: hydrating
    // through `update` would persist the values that were just read.
    hydrate: (ui) =>
      set({
        railCollapsed: ui.railCollapsed,
        panelOpen: ui.panelOpen,
        panelTab: isPanelTab(ui.panelTab) ? ui.panelTab : PANEL_TABS[0],
        railWidth: ui.railWidth,
        panelWidth: ui.panelWidth,
      }),

    toggleRail: () => update({ railCollapsed: !get().railCollapsed }),
    togglePanel: () => update({ panelOpen: !get().panelOpen }),
    setPanelTab: (panelTab) => update({ panelTab }),

    setWidths: (railWidth, panelWidth) => {
      if (railWidth === get().railWidth && panelWidth === get().panelWidth) return;
      update({ railWidth, panelWidth });
    },

    // Not persisted: a modal that reopened itself on launch would be a bug.
    setSettingsOpen: (settingsOpen) => set({ settingsOpen }),

    openProjectSettings: (id) => set({ projectSettingsOpenId: id }),
    closeProjectSettings: () => set({ projectSettingsOpenId: null }),
  };
});

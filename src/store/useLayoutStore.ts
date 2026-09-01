import { create } from "zustand";

import {
  CANVAS_WIDTH_DEFAULT,
  LAYOUT_PERSIST_DEBOUNCE_MS,
  PANEL_WIDTH_DEFAULT,
  RAIL_WIDTH_DEFAULT,
} from "@/lib/constants";
import type { SuggestedCommand, UiSettings } from "@/lib/ipc";
import {
  applyTheme,
  isThemePreference,
  type ResolvedTheme,
  type ThemePreference,
} from "@/lib/theme";
import { useAppStore } from "@/store/useAppStore";

/**
 * Chrome state: which columns are showing, how wide, which panel tab, and
 * which settings window (if any) is open.
 *
 * SQLite is the source of truth for anything that survives a restart
 * (AGENTS.md section 6), so this is not `localStorage`. Writes are debounced
 * because a drag produces one change per pointer move. The settings windows
 * are not persisted: a window that reopened itself on launch would be a bug.
 */

/** Persistable inspector destinations, including development-only diagnostics. */
export const PANEL_TABS = ["activity", "diff", "history", "usage", "runs", "logs"] as const;
export type PanelTab = (typeof PANEL_TABS)[number];

/**
 * Destinations rendered by this build. Shipped builds keep the user surface
 * focused.
 *
 * `usage` is absent: it reports what the API key has spent across every
 * project, and the key is configured in the settings window, so that is where
 * it lives now. It stays in `PANEL_TABS` because a saved setting may still
 * name it, and rejecting that would refuse the whole layout.
 */
export const AVAILABLE_PANEL_TABS: readonly PanelTab[] = import.meta.env.DEV
  ? ["activity", "diff", "history", "runs", "logs"]
  : ["activity", "diff", "history"];

export function isPanelTab(value: string): value is PanelTab {
  return (PANEL_TABS as readonly string[]).includes(value);
}

export function isAvailablePanelTab(value: string): value is PanelTab {
  return (AVAILABLE_PANEL_TABS as readonly string[]).includes(value);
}

/** App Settings window sections (UX change U1). */
export const APP_SETTINGS_SECTIONS = ["provider", "limits", "usage", "shortcuts", "about"] as const;
export type AppSettingsSection = (typeof APP_SETTINGS_SECTIONS)[number];

/** Project Settings window sections (UX change U1). */
export const PROJECT_SETTINGS_SECTIONS = ["general", "commands", "context", "danger"] as const;
export type ProjectSettingsSection = (typeof PROJECT_SETTINGS_SECTIONS)[number];

export interface ProjectSettingsTarget {
  id: number;
  section: ProjectSettingsSection;
  /** Detected commands to pre-fill after a one-click import (U2); null otherwise. */
  prefill: SuggestedCommand[] | null;
}

interface LayoutState {
  railCollapsed: boolean;
  panelOpen: boolean;
  /** Transient wide inspector; deliberately not persisted across restarts. */
  inspectorExpanded: boolean;
  /**
   * Whether the rail was expanded when the preview took its space, so closing
   * the preview can put it back. Transient, like `inspectorExpanded`: it
   * describes one preview session, not a saved preference.
   */
  railCollapsedByCanvas: boolean;
  panelTab: PanelTab;
  railWidth: number;
  panelWidth: number;
  /** The live preview of the running project, beside the chat. */
  canvasOpen: boolean;
  canvasWidth: number;
  /** The user's choice: `system`, `dark`, or `light`. */
  theme: ThemePreference;
  /** Which palette is actually painted, with `system` resolved. */
  resolvedTheme: ResolvedTheme;
  /** App Settings window: null means closed. */
  appSettings: AppSettingsSection | null;
  /** Project Settings window: null means closed. */
  projectSettings: ProjectSettingsTarget | null;

  hydrate: (ui: UiSettings) => void;
  toggleRail: () => void;
  togglePanel: () => void;
  toggleInspectorExpanded: () => void;
  closeInspector: () => void;
  setPanelTab: (tab: PanelTab) => void;
  /** Select a tool and guarantee that the inspector is visible. */
  openInspector: (tab: PanelTab) => void;
  setWidths: (railWidth: number, panelWidth: number) => void;
  setTheme: (theme: ThemePreference) => void;
  /** Re-resolve `system` after the desktop's own setting changed. */
  refreshSystemTheme: () => void;
  /** Show the preview, whatever state it is in. */
  openCanvas: () => void;
  toggleCanvas: () => void;
  closeCanvas: () => void;
  setCanvasWidth: (width: number) => void;
  openAppSettings: (section?: AppSettingsSection) => void;
  closeAppSettings: () => void;
  openProjectSettings: (
    id: number,
    section?: ProjectSettingsSection,
    prefill?: SuggestedCommand[] | null,
  ) => void;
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
    canvasOpen: state.canvasOpen,
    canvasWidth: state.canvasWidth,
    theme: state.theme,
  };
}

/**
 * The rail state to return to when the preview closes.
 *
 * Only a rail the preview itself collapsed is expanded again. One the user
 * collapsed stays collapsed, because that is a choice they made and closing
 * the preview is not a request to undo it.
 */
function railAfterCanvas(get: () => LayoutState): { railCollapsed?: boolean } {
  return get().railCollapsedByCanvas ? { railCollapsed: false } : {};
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
    inspectorExpanded: false,
    railCollapsedByCanvas: false,
    panelTab: PANEL_TABS[0],
    railWidth: RAIL_WIDTH_DEFAULT,
    panelWidth: PANEL_WIDTH_DEFAULT,
    canvasOpen: false,
    canvasWidth: CANVAS_WIDTH_DEFAULT,
    theme: "dark",
    resolvedTheme: "dark",
    appSettings: null,
    projectSettings: null,

    // Seeded from the backend on load. Deliberately not a write: hydrating
    // through `update` would persist the values that were just read.
    hydrate: (ui) =>
      set({
        railCollapsed: ui.railCollapsed,
        panelOpen: ui.panelOpen,
        panelTab: isAvailablePanelTab(ui.panelTab) ? ui.panelTab : PANEL_TABS[0],
        railWidth: ui.railWidth,
        panelWidth: ui.panelWidth,
        canvasOpen: ui.canvasOpen,
        canvasWidth: ui.canvasWidth,
        // Applied as it is read, so the palette is right on the first paint
        // rather than flashing dark and correcting itself.
        ...(() => {
          const theme = isThemePreference(ui.theme) ? ui.theme : "dark";
          return { theme, resolvedTheme: applyTheme(theme) };
        })(),
      }),

    setTheme: (theme) => {
      const resolvedTheme = applyTheme(theme);
      set({ resolvedTheme });
      update({ theme });
    },

    // Only matters while the choice is `system`; harmless otherwise, and
    // checking here rather than at the listener means switching to `system`
    // takes effect without a restart.
    refreshSystemTheme: () => {
      if (get().theme !== "system") return;
      set({ resolvedTheme: applyTheme("system") });
    },

    toggleRail: () => update({ railCollapsed: !get().railCollapsed }),
    togglePanel: () => {
      const panelOpen = !get().panelOpen;
      set({ inspectorExpanded: false });
      // The inspector and the canvas cannot both sit beside the chat without
      // pushing it under its minimum width, so opening one closes the other.
      update(panelOpen ? { panelOpen, canvasOpen: false } : { panelOpen });
    },
    toggleInspectorExpanded: () => {
      if (!get().panelOpen) update({ panelOpen: true });
      set({ inspectorExpanded: !get().inspectorExpanded });
    },
    closeInspector: () => {
      set({ inspectorExpanded: false });
      update({ panelOpen: false });
    },
    setPanelTab: (panelTab) =>
      update({ panelTab: isAvailablePanelTab(panelTab) ? panelTab : PANEL_TABS[0] }),
    openInspector: (panelTab) => {
      set({ inspectorExpanded: false });
      update({
        panelTab: isAvailablePanelTab(panelTab) ? panelTab : PANEL_TABS[0],
        panelOpen: true,
        canvasOpen: false,
      });
    },

    setWidths: (railWidth, panelWidth) => {
      if (railWidth === get().railWidth && panelWidth === get().panelWidth) return;
      update({ railWidth, panelWidth });
    },

    openCanvas: () => {
      if (get().canvasOpen) return;
      // The window's 900 px minimum cannot hold the rail, chat, inspector and
      // canvas at once. Opening the canvas closes the inspector so the chat
      // keeps its width, and collapses the rail for the same reason.
      //
      // The rail comes back when the preview closes: the preview needs the
      // width more than the project list does while a page is being watched,
      // but a rail the preview collapsed is not a preference the user
      // expressed. `railCollapsed` is persisted, hence the transient flag
      // recording who collapsed it — without it, opening the preview once
      // would quietly rewrite the user's saved layout.
      const collapsedByCanvas = !get().railCollapsed;
      set({ inspectorExpanded: false, railCollapsedByCanvas: collapsedByCanvas });
      update({ canvasOpen: true, panelOpen: false, railCollapsed: true });
    },

    toggleCanvas: () => {
      if (!get().canvasOpen) {
        get().openCanvas();
        return;
      }
      // Closing leaves the inspector as the user left it.
      update({ canvasOpen: false, ...railAfterCanvas(get) });
      set({ railCollapsedByCanvas: false });
    },
    closeCanvas: () => {
      update({ canvasOpen: false, ...railAfterCanvas(get) });
      set({ railCollapsedByCanvas: false });
    },
    setCanvasWidth: (canvasWidth) => {
      if (canvasWidth === get().canvasWidth) return;
      update({ canvasWidth });
    },

    openAppSettings: (section = "provider") => set({ appSettings: section, projectSettings: null }),
    closeAppSettings: () => set({ appSettings: null }),

    openProjectSettings: (id, section = "general", prefill = null) =>
      set({ projectSettings: { id, section, prefill }, appSettings: null }),
    closeProjectSettings: () => set({ projectSettings: null }),
  };
});

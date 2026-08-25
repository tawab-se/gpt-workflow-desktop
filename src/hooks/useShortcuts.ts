import { useEffect } from "react";

import { useChatStore } from "@/store/useChatStore";
import { useProjectStore } from "@/store/useProjectStore";
import { PANEL_TABS, useLayoutStore } from "@/store/useLayoutStore";

/**
 * The one keyboard table. Section 20's shortcuts live here and nowhere else,
 * so the list in `prompts/app-shell.md` section 4 has a single counterpart in
 * the code.
 *
 * `Ctrl+Enter` is not here: it belongs to the composer, and a global handler
 * would fire it with the composer unfocused.
 */
interface Shortcut {
  /** `event.key`, lowercased. */
  key: string;
  description: string;
  run: () => void;
}

function shortcuts(): Shortcut[] {
  const layout = useLayoutStore.getState();

  return [
    { key: "b", description: "Toggle the rail", run: layout.toggleRail },
    { key: ".", description: "Toggle the side panel", run: layout.togglePanel },
    ...PANEL_TABS.map((tab, index) => ({
      key: String(index + 1),
      description: `Show the ${tab} tab`,
      run: () => {
        // A tab shortcut that left the panel hidden would look like a no-op.
        if (!useLayoutStore.getState().panelOpen) layout.togglePanel();
        layout.setPanelTab(tab);
      },
    })),
    {
      key: "n",
      description: "New conversation",
      run: () => {
        const projectId = useProjectStore.getState().activeProjectId;
        if (projectId !== null) void useChatStore.getState().newConversation(projectId);
      },
    },
    {
      key: ",",
      description: "Open settings",
      run: () => layout.setSettingsOpen(true),
    },
  ];
}

/**
 * A dialog or sheet is modal, so nothing behind it should respond to a
 * shortcut. Asking the DOM covers every Radix modal in the tree, including
 * ones a later phase adds, which a boolean in the store would not.
 */
function modalIsOpen(): boolean {
  return (
    document.querySelector(
      "[data-slot='dialog-content'], [data-slot='sheet-content']",
    ) !== null
  );
}

export function useShortcuts() {
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (!event.ctrlKey || event.altKey || event.shiftKey || event.metaKey) return;
      if (modalIsOpen()) return;

      const match = shortcuts().find((s) => s.key === event.key.toLowerCase());
      if (!match) return;

      event.preventDefault();
      match.run();
    }

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}

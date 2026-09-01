import { useEffect } from "react";

import { IS_MAC, matches, type Shortcut } from "@/lib/shortcuts";
import { useChangesetStore } from "@/store/useChangesetStore";
import { useChatStore } from "@/store/useChatStore";
import { useProjectStore } from "@/store/useProjectStore";
import { AVAILABLE_PANEL_TABS, useLayoutStore } from "@/store/useLayoutStore";

/**
 * The one keyboard table, and the guard that decides when it may fire.
 *
 * Every binding lives here so the help dialog and the handler cannot disagree
 * about what a key does. What each shortcut is for, and why some keys are
 * deliberately left alone, is documented in `lib/shortcuts.ts`.
 */

/**
 * Focus a control by its accessible name.
 *
 * The selector is the `aria-label` the component already needs for screen
 * readers, so a shortcut cannot drift from the control it targets the way a
 * ref threaded through three components would. A control that is not on
 * screen simply does not focus, which is the right outcome for a shortcut
 * whose target is hidden.
 */
function focusByLabel(label: string): boolean {
  const element = document.querySelector<HTMLElement>(`[aria-label="${label}"]`);
  element?.focus();
  return element !== null;
}

/** A shortcut plus what it does. The table the handler walks. */
interface Binding extends Shortcut {
  run: () => void;
}

/**
 * The panel tabs, numbered. `Ctrl+1`…`Ctrl+5` is what editors use for
 * switching views, so it needs no explanation to anyone who has used one.
 */
function tabBindings(): Binding[] {
  const layout = useLayoutStore.getState();
  return AVAILABLE_PANEL_TABS.map((tab, index) => ({
    key: String(index + 1),
    chord: "primary" as const,
    group: "Panels" as const,
    description: `Show the ${tab} tab`,
    run: () => layout.openInspector(tab),
  }));
}

export function bindings(): Binding[] {
  const layout = useLayoutStore.getState();
  const chat = useChatStore.getState();
  const projects = useProjectStore.getState();

  /** The proposal a shortcut should act on: the newest one still pending. */
  const pendingChangeset = (): number | null => {
    const { views } = useChangesetStore.getState();
    const ids = Object.keys(views)
      .map(Number)
      .filter((id) => views[id]?.changeset.status === "proposed")
      .sort((a, b) => b - a);
    return ids[0] ?? null;
  };

  return [
    // --- Chat ------------------------------------------------------------
    {
      key: "n",
      chord: "primary",
      group: "Chat",
      description: "Start a new chat",
      run: () => {
        const projectId = projects.activeProjectId;
        if (projectId !== null) void chat.newConversation(projectId);
      },
    },
    {
      key: "escape",
      chord: "none",
      group: "Chat",
      description: "Stop the model while it is working",
      run: () => {
        // Only meaningful mid-turn. Escape is also how a dialog closes, and
        // the guard below keeps this from firing while one is open.
        if (useChatStore.getState().streamingMessageId !== null) {
          void useChatStore.getState().cancel();
        }
      },
    },
    {
      key: "l",
      chord: "primary-shift",
      group: "Chat",
      description: "Focus the message box",
      run: () => focusByLabel("Message"),
    },

    // --- Changes ---------------------------------------------------------
    // Applying writes to the user's files and reverting undoes it, so both
    // take Shift: a slip on a single chord must not touch the project.
    {
      key: "enter",
      chord: "primary-shift",
      group: "Changes",
      description: "Apply the pending proposal",
      run: () => {
        const id = pendingChangeset();
        if (id !== null) void useChangesetStore.getState().apply(id);
      },
    },
    {
      key: "d",
      chord: "primary",
      group: "Changes",
      description: "Review the pending proposal's diff",
      run: () => {
        const id = pendingChangeset();
        if (id !== null) void useChangesetStore.getState().viewDiff(id);
      },
    },

    // --- Project ---------------------------------------------------------
    {
      key: "o",
      chord: "primary",
      group: "Project",
      description: "Add a project folder",
      run: () => void projects.importProject(),
    },

    // --- Layout ----------------------------------------------------------
    {
      key: "b",
      chord: "primary",
      group: "Layout",
      description: "Show or hide the sidebar",
      run: layout.toggleRail,
    },
    {
      key: "e",
      chord: "primary",
      group: "Layout",
      description: "Show or hide the preview",
      run: layout.toggleCanvas,
    },
    {
      key: ".",
      chord: "primary",
      group: "Layout",
      description: "Show or hide the side panel",
      run: layout.togglePanel,
    },
    {
      key: "\\",
      chord: "primary",
      group: "Layout",
      description: "Widen or restore the side panel",
      run: layout.toggleInspectorExpanded,
    },

    // --- Panels ----------------------------------------------------------
    ...tabBindings(),

    {
      key: "f",
      chord: "primary",
      group: "Chat",
      description: "Search your chats",
      run: () => {
        // The box only renders once there are enough chats to search, so a
        // miss is expected rather than an error.
        focusByLabel("Search conversations");
      },
    },

    // --- Preview ---------------------------------------------------------
    {
      // Deliberately Ctrl+Shift+R rather than Ctrl+R. Ctrl+R is the webview's
      // own page reload, and nothing in the Tauri config suppresses it — a
      // binding there would race the browser and could restart the app,
      // losing the chat. Shift keeps the preview's reload clear of it.
      key: "r",
      chord: "primary-shift",
      group: "Layout",
      description: "Reload the preview",
      run: () => {
        const button = document.querySelector<HTMLButtonElement>(
          '[aria-label="Reload preview"]',
        );
        button?.click();
      },
    },

    {
      key: "t",
      chord: "primary-shift",
      group: "Layout",
      description: "Switch between the light and dark theme",
      run: () => {
        // Cycles the two palettes rather than stepping through `system`: a
        // keyboard shortcut is for flipping the look, and landing on "follow
        // the system" would appear to do nothing when the system agrees with
        // where you just were. `system` stays available in the menu.
        const layout = useLayoutStore.getState();
        layout.setTheme(layout.resolvedTheme === "dark" ? "light" : "dark");
      },
    },

    // --- Settings and help -----------------------------------------------
    {
      key: ",",
      chord: "primary",
      group: "Project",
      description: "Open settings",
      run: () => layout.openAppSettings(),
    },
    {
      key: "/",
      chord: "primary",
      group: "Help",
      description: "Show the keyboard shortcuts",
      run: () => layout.openAppSettings("shortcuts"),
    },
  ];
}

/**
 * Shortcuts the platform or a focused field owns. Listed so the help dialog
 * can show them, never bound — intercepting these is what breaks them.
 */
export const NATIVE_SHORTCUTS: Shortcut[] = [
  { key: "c", chord: "primary", group: "Editing", description: "Copy", native: true },
  { key: "v", chord: "primary", group: "Editing", description: "Paste", native: true },
  { key: "x", chord: "primary", group: "Editing", description: "Cut", native: true },
  { key: "a", chord: "primary", group: "Editing", description: "Select all", native: true },
  { key: "z", chord: "primary", group: "Editing", description: "Undo in the message box", native: true },
  {
    key: "z",
    chord: "primary-shift",
    group: "Editing",
    description: "Redo in the message box",
    native: true,
  },
  {
    key: "enter",
    chord: "none",
    group: "Chat",
    description: "Send the message",
    native: true,
  },
  {
    key: "enter",
    chord: "shift",
    group: "Chat",
    description: "New line in the message box",
    native: true,
  },
  {
    key: "@",
    chord: "none",
    group: "Chat",
    description: "Add files to context, from the message box",
    native: true,
  },
  {
    key: "arrowup",
    chord: "none",
    group: "Changes",
    description: "Move through the changed-file list",
    native: true,
  },
];

/**
 * Whether the event came from somewhere the user is typing.
 *
 * A global handler that fires while a text field has focus is worse than no
 * handler: `Ctrl+B` in the middle of writing a prompt would toggle the sidebar
 * instead of doing nothing, and the user would learn to distrust the keyboard.
 * `contentEditable` is included because a rich-text field is still typing.
 *
 * Escape is the exception: it is how you stop what is running, and needing to
 * click out of the composer first would defeat the point.
 */
function isTyping(event: KeyboardEvent): boolean {
  const target = event.target;
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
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
      // Escape reaches the handler from anywhere, including the composer, so
      // a run can be stopped without first clicking away from what you were
      // typing. A modal still swallows it: there, Escape closes the modal.
      const isEscape = event.key === "Escape";
      if (modalIsOpen()) return;
      if (isTyping(event) && !isEscape) return;

      const match = bindings().find(
        (binding) => !binding.native && matches(event, binding),
      );
      if (!match?.run) return;

      event.preventDefault();
      match.run();
    }

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}

export { IS_MAC };

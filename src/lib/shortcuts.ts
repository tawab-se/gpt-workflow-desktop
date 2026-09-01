/**
 * The app's keyboard scheme, as data.
 *
 * One table, so the handler, the help dialog, and any future settings screen
 * all read the same source and cannot drift apart. A shortcut nobody can
 * discover is barely a feature, so the descriptions here are written to be
 * shown to the user rather than to explain the code.
 *
 * Three rules shape the choices:
 *
 * 1. Never take a key the platform already owns. `Ctrl+C`, `Ctrl+V`, `Ctrl+X`,
 *    `Ctrl+A` and the arrow keys are the webview's own clipboard and selection
 *    handling; they work already, and binding them would break them. `Ctrl+Z`
 *    and `Ctrl+Y` belong to whichever text field has focus.
 * 2. Nothing destructive on a bare chord. Applying a change, reverting a run,
 *    or deleting a chat all reach through to the user's files or history, and a
 *    mistyped shortcut is not consent. Those get `Ctrl+Shift+…` at most, and
 *    the irreversible ones keep their confirmation dialog.
 * 3. A shortcut must not fire while the user is typing. That is enforced in
 *    `useShortcuts`, not here.
 */

/** The modifier a shortcut needs, beyond the platform's primary key. */
export type Chord = "primary" | "primary-shift" | "shift" | "none";

export interface Shortcut {
  /** `KeyboardEvent.key`, lowercased. */
  key: string;
  chord: Chord;
  /** What the user sees in the help dialog. */
  description: string;
  /** The group it is listed under. */
  group: ShortcutGroup;
  /**
   * True when the action is handled by the browser or by a focused component
   * rather than by the global handler. Listed for discoverability, never
   * bound — binding these is what breaks them.
   */
  native?: boolean;
}

export type ShortcutGroup =
  | "Chat"
  | "Changes"
  | "Project"
  | "Layout"
  | "Panels"
  | "Editing"
  | "Help";

/**
 * macOS labels the primary modifier Cmd and everyone else labels it Ctrl.
 *
 * Checked once at module load: the platform does not change while the app is
 * running, and `navigator.platform` is deprecated but is the only check that
 * works in a webview without a Tauri round-trip. `userAgentData` is consulted
 * first where it exists.
 */
export const IS_MAC: boolean = (() => {
  const data = (
    navigator as Navigator & { userAgentData?: { platform?: string } }
  ).userAgentData;
  const platform = data?.platform ?? navigator.platform ?? "";
  return /mac/i.test(platform);
})();

/** The primary modifier's symbol, for labels. */
const PRIMARY = IS_MAC ? "⌘" : "Ctrl";
const SHIFT = IS_MAC ? "⇧" : "Shift";

/** How a key reads in the help dialog: `n` becomes `N`, `,` stays `,`. */
function keyLabel(key: string): string {
  const named: Record<string, string> = {
    enter: "Enter",
    escape: "Esc",
    arrowup: "↑",
    arrowdown: "↓",
    arrowleft: "←",
    arrowright: "→",
    "/": "/",
    ",": ",",
    ".": ".",
    "?": "?",
  };
  return named[key] ?? key.toUpperCase();
}

/** The printable form of a shortcut, e.g. `Ctrl+Shift+A` or `⌘⇧A`. */
export function shortcutLabel(shortcut: Shortcut): string {
  const parts: string[] = [];
  if (shortcut.chord === "primary" || shortcut.chord === "primary-shift") {
    parts.push(PRIMARY);
  }
  if (shortcut.chord === "primary-shift" || shortcut.chord === "shift") {
    parts.push(SHIFT);
  }
  parts.push(keyLabel(shortcut.key));
  return IS_MAC ? parts.join("") : parts.join("+");
}

/**
 * Whether an event matches a shortcut's chord.
 *
 * `metaKey` is the primary modifier on macOS and `ctrlKey` everywhere else, so
 * the wrong one is rejected rather than treated as equivalent — otherwise
 * `Ctrl+N` on a Mac would fire an action the user meant for the terminal.
 */
export function matches(event: KeyboardEvent, shortcut: Shortcut): boolean {
  if (event.key.toLowerCase() !== shortcut.key) return false;

  const primary = IS_MAC ? event.metaKey : event.ctrlKey;
  const wrongPrimary = IS_MAC ? event.ctrlKey : event.metaKey;

  switch (shortcut.chord) {
    case "primary":
      return primary && !event.shiftKey && !event.altKey && !wrongPrimary;
    case "primary-shift":
      return primary && event.shiftKey && !event.altKey && !wrongPrimary;
    case "shift":
      return event.shiftKey && !primary && !wrongPrimary && !event.altKey;
    case "none":
      return (
        !primary && !wrongPrimary && !event.shiftKey && !event.altKey
      );
  }
}

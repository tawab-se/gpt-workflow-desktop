import { useMemo } from "react";

import { IS_MAC, shortcutLabel, type Shortcut, type ShortcutGroup } from "@/lib/shortcuts";
import { bindings, NATIVE_SHORTCUTS } from "@/hooks/useShortcuts";

/**
 * The keyboard reference.
 *
 * Read from the same table the handler walks, so this cannot fall out of date
 * the way a hand-written list would: a binding added to `useShortcuts` appears
 * here without anyone remembering to add it.
 *
 * The keys the platform owns — copy, paste, undo — are listed too. They are
 * not bound by the app, but a user looking for "how do I copy" should find an
 * answer rather than nothing, and seeing them here is also what explains why
 * they are absent from the app's own list.
 */

/** The order groups are shown in: what you use most, first. */
const GROUP_ORDER: ShortcutGroup[] = [
  "Chat",
  "Changes",
  "Layout",
  "Panels",
  "Project",
  "Editing",
  "Help",
];

export function ShortcutsTab() {
  const grouped = useMemo(() => {
    const all: Shortcut[] = [
      ...bindings().map(({ key, chord, description, group, native }) => ({
        key,
        chord,
        description,
        group,
        native,
      })),
      ...NATIVE_SHORTCUTS,
    ];

    // A key can appear in both tables — Enter is sent by the composer and
    // listed as a binding — so the first description for a given label wins.
    const seen = new Set<string>();
    const byGroup = new Map<ShortcutGroup, Shortcut[]>();
    for (const shortcut of all) {
      const identity = `${shortcut.group}:${shortcutLabel(shortcut)}`;
      if (seen.has(identity)) continue;
      seen.add(identity);
      const list = byGroup.get(shortcut.group) ?? [];
      list.push(shortcut);
      byGroup.set(shortcut.group, list);
    }
    return byGroup;
  }, []);

  return (
    <div className="space-y-5">
      <p className="text-muted-foreground text-xs">
        {IS_MAC
          ? "⌘ is the primary modifier on this Mac."
          : "Ctrl is the primary modifier on this system."}{" "}
        Shortcuts do not fire while you are typing in a text box, so the message
        box keeps its own keys.
      </p>

      {GROUP_ORDER.filter((group) => grouped.has(group)).map((group) => (
        <section key={group} className="space-y-2">
          <h3 className="text-muted-foreground text-[11px] font-medium tracking-wide uppercase">
            {group}
          </h3>
          <ul className="divide-border border-border divide-y rounded-md border">
            {grouped.get(group)?.map((shortcut) => (
              <li
                key={`${shortcut.key}-${shortcut.chord}-${shortcut.description}`}
                className="flex items-center justify-between gap-4 px-3 py-2"
              >
                <span className="text-foreground min-w-0 text-xs">
                  {shortcut.description}
                </span>
                <kbd className="border-border bg-muted text-foreground shrink-0 rounded border px-1.5 py-0.5 font-mono text-[11px] whitespace-nowrap">
                  {shortcutLabel(shortcut)}
                </kbd>
              </li>
            ))}
          </ul>
        </section>
      ))}

      <p className="text-muted-foreground text-[11px]">
        Applying a change and stopping a run are the only shortcuts that alter
        anything. Applying takes Shift on purpose, and every irreversible action
        still asks first.
      </p>
    </div>
  );
}

/**
 * Applying the theme to the document.
 *
 * The palettes live in `index.css` keyed off `data-theme` on `<html>`. This
 * module's only job is deciding which value that attribute holds, which means
 * resolving `system` to a concrete side: CSS cannot express "follow the system
 * unless the user chose otherwise" in a single rule, and expressing it with a
 * `prefers-color-scheme` query would need a second copy of every light
 * declaration. One list of values, resolved here.
 */

/** What the user chose. `system` follows the desktop's own setting. */
export type ThemePreference = "system" | "dark" | "light";

/** What is actually painted. `system` has been resolved away. */
export type ResolvedTheme = "dark" | "light";

export const THEME_PREFERENCES: readonly ThemePreference[] = [
  "system",
  "dark",
  "light",
] as const;

export function isThemePreference(value: string): value is ThemePreference {
  return (THEME_PREFERENCES as readonly string[]).includes(value);
}

/** The desktop's own preference, or dark when it does not say. */
export function systemTheme(): ResolvedTheme {
  return window.matchMedia?.("(prefers-color-scheme: light)").matches
    ? "light"
    : "dark";
}

export function resolveTheme(preference: ThemePreference): ResolvedTheme {
  return preference === "system" ? systemTheme() : preference;
}

/**
 * Put the resolved theme on `<html>`.
 *
 * Also mirrored onto `document.documentElement.style.colorScheme`, so the
 * browser's own widgets — native scrollbars, the text caret, form controls
 * inside the preview's chrome — match the page rather than staying dark on a
 * light ground.
 */
export function applyTheme(preference: ThemePreference): ResolvedTheme {
  const resolved = resolveTheme(preference);
  const root = document.documentElement;
  root.dataset.theme = resolved;
  root.style.colorScheme = resolved;
  return resolved;
}

/**
 * Watch the desktop's setting, for a user on `system`.
 *
 * Returns a teardown. The listener is registered regardless of the current
 * preference and checks it on fire, because someone can switch to `system`
 * while the app is open and should not have to restart for it to take effect.
 */
export function watchSystemTheme(onChange: () => void): () => void {
  const query = window.matchMedia?.("(prefers-color-scheme: light)");
  if (!query) return () => {};
  query.addEventListener("change", onChange);
  return () => query.removeEventListener("change", onChange);
}

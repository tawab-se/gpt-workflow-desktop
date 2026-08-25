import { createHighlighter, type Highlighter } from "shiki";

import { DIFF_HIGHLIGHT_LANGS } from "@/lib/constants";

/**
 * Module-level singleton (W7). Shiki's grammar/theme load is not free, so it
 * happens exactly once no matter how many `FileDiffView`s mount — the pinned
 * grammar set from `DIFF_HIGHLIGHT_LANGS` and the one theme this app uses.
 *
 * `createHighlighter`'s lang/theme entries are lazy loaders keyed by name;
 * only the ones passed here are ever fetched, so this stays a small,
 * code-split chunk rather than pulling in every language Shiki bundles.
 */
let highlighterPromise: Promise<Highlighter> | null = null;

function getHighlighter(): Promise<Highlighter> {
  if (!highlighterPromise) {
    highlighterPromise = createHighlighter({
      langs: [...DIFF_HIGHLIGHT_LANGS],
      themes: ["github-dark-default"],
    });
  }
  return highlighterPromise;
}

const KNOWN_LANGS: readonly string[] = DIFF_HIGHLIGHT_LANGS;

/**
 * Resolve a `FileDiff.language` value to a grammar this module actually
 * loaded. Unknown languages fall back to plain text rather than asking Shiki
 * for a grammar it never fetched.
 */
function resolveLang(language: string): string | null {
  const normalized = language.trim().toLowerCase();
  return KNOWN_LANGS.includes(normalized) ? normalized : null;
}

/**
 * Tokenise `code` to inline `<span style="color:...">` HTML on the
 * decision-14 ground, with no wrapping `<pre>`/`<code>` — the diff viewer
 * supplies its own line structure via `renderContent`, so only the token
 * spans are wanted here.
 *
 * Returns `null` when the language is unrecognised so the caller can fall
 * back to plain text instead of asking Shiki for a grammar it never loaded.
 */
export async function highlightInline(
  code: string,
  language: string,
): Promise<string | null> {
  const lang = resolveLang(language);
  if (!lang) return null;

  const highlighter = await getHighlighter();
  return highlighter.codeToHtml(code, {
    lang,
    theme: "github-dark-default",
    structure: "inline",
    // Remap the theme's own background/foreground onto the decision-14
    // tokens (`#0d0f12` ground, `#eef1f5` foreground) instead of GitHub's
    // literal colours, so highlighted code sits on the same surface as the
    // rest of the app. Only the two chrome colours are replaced — token
    // colours (keywords, strings, ...) are left as Shiki resolved them.
    colorReplacements: {
      "github-dark-default": {
        "#0d1117": "#0d0f12",
        "#e6edf3": "#eef1f5",
      },
    },
  });
}

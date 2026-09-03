import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import ReactDiffViewer, {
  defaultDarkHighlightTheme,
  defaultLightHighlightTheme,
} from "react-diff-viewer-continued";

import {
  DIFF_HIGHLIGHT_LANGS,
  DIFF_HIGHLIGHT_MAX_LINES,
  DIFF_LARGE_FILE_LINES,
  DIFF_MAX_RENDERED_LINES,
} from "@/lib/constants";
import type { FileDiff } from "@/lib/ipc";
import { useLayoutStore } from "@/store/useLayoutStore";

/**
 * The diff viewer's own palette, expressed as tokens.
 *
 * `color-mix` rather than a fixed rgba so the added and removed tints follow
 * whichever status colour is in force: the light palette darkens `--success`
 * and `--destructive` considerably, and a tint mixed from the dark values
 * would be a highlighter streak on white.
 *
 * The same object serves both sides. Every value resolves through a custom
 * property, so the palette in force decides the result and there is nothing to
 * keep in sync.
 */
const DIFF_VARIABLES = {
  diffViewerBackground: "var(--background)",
  diffViewerColor: "var(--foreground)",
  gutterBackground: "var(--card)",
  gutterBackgroundDark: "var(--background)",
  gutterColor: "var(--muted-foreground)",
  addedGutterColor: "var(--muted-foreground)",
  removedGutterColor: "var(--muted-foreground)",
  // 18% rather than 12%: darkening the status tokens for the light palette
  // made a 12% tint lighter, not darker, so the changed rows stopped reading.
  addedBackground: "color-mix(in oklab, var(--success) 18%, transparent)",
  removedBackground: "color-mix(in oklab, var(--destructive) 18%, transparent)",
  addedGutterBackground: "color-mix(in oklab, var(--success) 18%, transparent)",
  removedGutterBackground: "color-mix(in oklab, var(--destructive) 18%, transparent)",
  wordAddedBackground: "color-mix(in oklab, var(--success) 32%, transparent)",
  wordRemovedBackground: "color-mix(in oklab, var(--destructive) 32%, transparent)",
  codeFoldBackground: "var(--muted)",
  codeFoldGutterBackground: "var(--muted)",
  codeFoldContentColor: "var(--muted-foreground)",
  // Left at the library's defaults these are a mid-grey band and a slab of
  // near-black, both of which announce themselves on a light ground.
  emptyLineBackground: "var(--background)",
  changedBackground: "color-mix(in oklab, var(--warning) 12%, transparent)",
  highlightBackground: "color-mix(in oklab, var(--info) 14%, transparent)",
  highlightGutterBackground: "color-mix(in oklab, var(--info) 20%, transparent)",
  diffViewerTitleBackground: "var(--card)",
  diffViewerTitleColor: "var(--foreground)",
  diffViewerTitleBorderColor: "var(--border)",
};

/**
 * GitHub's light syntax palette, with the four families that fail on this
 * app's diff ground darkened.
 *
 * The library applies syntax colours as inline styles on every token, so no
 * stylesheet can correct them — the object has to be right before it is handed
 * over. GitHub tunes its palette for pure white; the diff sits on `--background`
 * (#f7f8fa) and rows carry a status tint on top of that, which pushed keyword,
 * tag, variable and comment under 4.5:1.
 *
 * Built by replacing colours rather than naming tokens, because each of these
 * hex values is shared by several token types — `#d73a49` is operator, keyword
 * and atrule — and listing them by hand is how one gets missed.
 */
const LIGHT_SYNTAX_FIXES: Record<string, string> = {
  "#d73a49": "#b31d28", // operator, keyword, atrule
  "#22863a": "#1a6b2f", // tag, inserted, entity
  "#e36209": "#8f4000", // important, variable
  "#6a737d": "#545c66", // comment, prolog, doctype, cdata
};

const LIGHT_HIGHLIGHT_THEME = Object.fromEntries(
  Object.entries(defaultLightHighlightTheme).map(([token, colour]) => [
    token,
    typeof colour === "string" ? (LIGHT_SYNTAX_FIXES[colour] ?? colour) : colour,
  ]),
) as typeof defaultLightHighlightTheme;

function countLines(text: string): number {
  return text.length === 0 ? 0 : text.split("\n").length;
}

/**
 * Map a `FileDiff.language` to a language the diff viewer's built-in Prism
 * highlighter recognises, or `undefined` to render plain. The viewer maps
 * common aliases itself (`tsx`/`ts` → typescript, `html`/`xml` → markup), so
 * the pinned set from `DIFF_HIGHLIGHT_LANGS` passes straight through.
 */
function highlightLanguage(language: string): string | undefined {
  const normalized = language.trim().toLowerCase();
  return (DIFF_HIGHLIGHT_LANGS as readonly string[]).includes(normalized)
    ? normalized
    : undefined;
}

/**
 * One file's diff: a header (name, per-file collapse) and, once expanded,
 * `react-diff-viewer-continued` wired to Shiki via `renderContent` (the
 * library's own documented seam for a custom highlighter — see its README's
 * "Syntax Highlighting" section, which does the same thing with Prism).
 */
export function FileDiffView({ file }: { file: FileDiff }) {
  // Which syntax palette to hand the library. Read from the store rather than
  // from the DOM so a theme change re-renders the diff.
  const isDark = useLayoutStore((s) => s.resolvedTheme) === "dark";
  const lineCount = useMemo(
    () => Math.max(countLines(file.oldText), countLines(file.newText)),
    [file.oldText, file.newText],
  );
  const isLarge = lineCount > DIFF_LARGE_FILE_LINES;
  // Beyond this the viewer is not asked to draw at all: see
  // `DIFF_MAX_RENDERED_LINES`.
  const tooLargeToRender = lineCount > DIFF_MAX_RENDERED_LINES;

  // The large-file guard starts a file collapsed; anything smaller starts
  // open. Per-file collapse (independent of size) is the same piece of
  // state, so a small file can still be tucked away by hand.
  const [expanded, setExpanded] = useState(!isLarge && !tooLargeToRender);

  // Only highlight up to a size cap; a huge file renders plain so a single
  // diff never blocks on tokenising tens of thousands of lines.
  const language = lineCount <= DIFF_HIGHLIGHT_MAX_LINES
    ? highlightLanguage(file.language)
    : undefined;

  return (
    <div className="border-border border-b last:border-b-0">
      <button
        type="button"
        onClick={() => setExpanded((v) => !v)}
        className="hover:bg-accent/50 flex w-full items-center gap-2 px-3 py-2 text-left outline-none focus-visible:bg-accent/50"
        aria-expanded={expanded}
      >
        {expanded ? (
          <ChevronDown className="text-muted-foreground size-3.5 shrink-0" strokeWidth={1.5} />
        ) : (
          <ChevronRight className="text-muted-foreground size-3.5 shrink-0" strokeWidth={1.5} />
        )}
        <span className="truncate font-mono text-ui">{file.path}</span>
        <span className="text-muted-foreground ml-auto shrink-0 font-mono text-[11px]">
          <span className="text-success">+{file.additions}</span>{" "}
          <span className="text-destructive">-{file.deletions}</span>
        </span>
      </button>

      {expanded && tooLargeToRender && (
        <p className="text-muted-foreground border-border border-t px-3 py-2 text-[11px]">
          {lineCount.toLocaleString()} lines — too large to display as a diff.
          The change is still part of this proposal and will be applied; open
          the file to read it.
        </p>
      )}

      {expanded && !tooLargeToRender && (
        // Unified, single-line rendering. The diff region's own scroll
        // container (in DiffPanel) supplies the horizontal scrollbar when a
        // line runs past the panel edge, and removes it once the inspector is
        // wide enough that every line fits.
        <div className="text-ui">
          {isLarge && (
            <p className="text-muted-foreground border-border border-t px-3 py-1.5 text-[11px]">
              {lineCount.toLocaleString()} lines — expanded on request.
            </p>
          )}
          <ReactDiffViewer
            oldValue={file.oldText}
            newValue={file.newText}
            splitView={false}
            useDarkTheme={isDark}
            hideLineNumbers={false}
            // Built-in Prism highlighting merges token colours with the diff
            // correctly, including on lines with word-level changes — so TSX,
            // HTML, CSS, etc. render in colour, not plain text.
            highlightLanguage={language}
            // The syntax palette is applied by the library as inline styles on
            // every token, so no stylesheet of ours can correct it — it has to
            // be the right one from the start. Dracula on a light ground leaves
            // off-white body text and pale-yellow strings unreadable.
            highlightTheme={isDark ? defaultDarkHighlightTheme : LIGHT_HIGHLIGHT_THEME}
            styles={{
              contentText: { whiteSpace: "pre", lineBreak: "normal", wordBreak: "normal" },
              diffContainer: {
                fontSize: "var(--text-ui)",
                width: "max-content",
                minWidth: "100%",
                tableLayout: "auto",
              },
              // Both keys are filled, and every value reads a token rather than
              // repeating one. These used to be hand-copied hex — the same
              // numbers as the dark palette, but frozen, so they would not have
              // followed a token change and did not apply at all under light.
              //
              // The library merges these onto its own defaults for whichever
              // side is active, so leaving a key out means inheriting that
              // side's raw defaults: near-white line numbers on a light gutter,
              // and a mid-grey band for empty lines.
              variables: {
                dark: DIFF_VARIABLES,
                light: DIFF_VARIABLES,
              },
            }}
          />
        </div>
      )}
    </div>
  );
}

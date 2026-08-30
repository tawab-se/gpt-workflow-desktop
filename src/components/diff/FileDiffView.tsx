import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import ReactDiffViewer, { defaultDarkHighlightTheme } from "react-diff-viewer-continued";

import { DIFF_HIGHLIGHT_LANGS, DIFF_HIGHLIGHT_MAX_LINES, DIFF_LARGE_FILE_LINES } from "@/lib/constants";
import type { FileDiff } from "@/lib/ipc";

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
  const lineCount = useMemo(
    () => Math.max(countLines(file.oldText), countLines(file.newText)),
    [file.oldText, file.newText],
  );
  const isLarge = lineCount > DIFF_LARGE_FILE_LINES;

  // The large-file guard starts a file collapsed; anything smaller starts
  // open. Per-file collapse (independent of size) is the same piece of
  // state, so a small file can still be tucked away by hand.
  const [expanded, setExpanded] = useState(!isLarge);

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

      {expanded && (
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
            useDarkTheme
            hideLineNumbers={false}
            // Built-in Prism highlighting merges token colours with the diff
            // correctly, including on lines with word-level changes — so TSX,
            // HTML, CSS, etc. render in colour, not plain text.
            highlightLanguage={language}
            highlightTheme={defaultDarkHighlightTheme}
            styles={{
              contentText: { whiteSpace: "pre", lineBreak: "normal", wordBreak: "normal" },
              diffContainer: {
                fontSize: "var(--text-ui)",
                width: "max-content",
                minWidth: "100%",
                tableLayout: "auto",
              },
              variables: {
                dark: {
                  diffViewerBackground: "#0d0f12",
                  diffViewerColor: "#eef1f5",
                  gutterBackground: "#12151a",
                  gutterBackgroundDark: "#0d0f12",
                  addedGutterBackground: "rgba(66,217,129,0.12)",
                  removedGutterBackground: "rgba(255,107,107,0.12)",
                  addedBackground: "rgba(66,217,129,0.08)",
                  removedBackground: "rgba(255,107,107,0.08)",
                  wordAddedBackground: "rgba(66,217,129,0.28)",
                  wordRemovedBackground: "rgba(255,107,107,0.28)",
                  codeFoldBackground: "#171b21",
                  codeFoldGutterBackground: "#171b21",
                },
              },
            }}
          />
        </div>
      )}
    </div>
  );
}

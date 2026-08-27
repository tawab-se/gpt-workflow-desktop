import { useEffect, useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import ReactDiffViewer from "react-diff-viewer-continued";

import { DIFF_HIGHLIGHT_MAX_LINES, DIFF_LARGE_FILE_LINES } from "@/lib/constants";
import type { FileDiff } from "@/lib/ipc";
import { cn } from "@/lib/utils";

import { highlightInline } from "./highlighter";

function countLines(text: string): number {
  return text.length === 0 ? 0 : text.split("\n").length;
}

/**
 * One file's diff: a header (name, per-file collapse) and, once expanded,
 * `react-diff-viewer-continued` wired to Shiki via `renderContent` (the
 * library's own documented seam for a custom highlighter — see its README's
 * "Syntax Highlighting" section, which does the same thing with Prism).
 */
export function FileDiffView({
  file,
  splitView,
  wrap,
}: {
  file: FileDiff;
  splitView: boolean;
  wrap: boolean;
}) {
  const lineCount = useMemo(
    () => Math.max(countLines(file.oldText), countLines(file.newText)),
    [file.oldText, file.newText],
  );
  const isLarge = lineCount > DIFF_LARGE_FILE_LINES;

  // The large-file guard starts a file collapsed; anything smaller starts
  // open. Per-file collapse (independent of size) is the same piece of
  // state, so a small file can still be tucked away by hand.
  const [expanded, setExpanded] = useState(!isLarge);

  const canHighlight = lineCount <= DIFF_HIGHLIGHT_MAX_LINES;
  // Text -> queue of rendered HTML for every line with that exact text,
  // across both sides. `renderContent` receives only the line's text (the
  // library's `renderLine` knows the side and line number, but its public
  // render-prop contract does not forward either), so a duplicated line
  // (blank lines, a lone `}`, ...) is matched FIFO instead of by position.
  // Since duplicate text tokenises identically, consuming the "wrong" queue
  // slot for a repeated line is never visible.
  const [highlighted, setHighlighted] = useState<Map<string, string[]> | null>(
    null,
  );

  useEffect(() => {
    if (!expanded || !canHighlight) {
      setHighlighted(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      const [oldHtml, newHtml] = await Promise.all([
        highlightInline(file.oldText, file.language),
        highlightInline(file.newText, file.language),
      ]);
      if (cancelled) return;
      if (oldHtml === null && newHtml === null) {
        setHighlighted(null);
        return;
      }
      // Shiki tokenises the whole side at once (so multi-line constructs
      // still lex correctly) and separates lines with real `\n` in the
      // inline-structure output; zip that back up against the plain-text
      // lines to build the text -> html queues.
      const byText = new Map<string, string[]>();
      const zip = (plain: string, html: string) => {
        const plainLines = plain.length ? plain.split("\n") : [];
        const htmlLines = html.split("\n");
        plainLines.forEach((text, i) => {
          const rendered = htmlLines[i];
          if (rendered === undefined) return;
          const queue = byText.get(text);
          if (queue) queue.push(rendered);
          else byText.set(text, [rendered]);
        });
      };
      if (oldHtml !== null) zip(file.oldText, oldHtml);
      if (newHtml !== null) zip(file.newText, newHtml);
      setHighlighted(byText);
    })();
    return () => {
      cancelled = true;
    };
  }, [expanded, canHighlight, file.oldText, file.newText, file.language]);

  // `renderContent` runs during render, so it must not mutate shared state —
  // each render gets its own copy of the per-text queues to consume via
  // `.shift()`, discarded when the render is done.
  const renderContent = useMemo(() => {
    if (!highlighted) return undefined;
    const queues = new Map<string, string[]>(
      Array.from(highlighted, ([text, htmls]) => [text, [...htmls]]),
    );
    return (source: string) => {
      const html = queues.get(source)?.shift();
      if (html === undefined) {
        return <span>{source}</span>;
      }
      // Trusted output from our own Shiki call, never user-supplied HTML.
      return <span dangerouslySetInnerHTML={{ __html: html }} />;
    };
  }, [highlighted]);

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
        <div className={cn("text-ui", !wrap && "overflow-x-auto")}>
          {isLarge && (
            <p className="text-muted-foreground border-border border-t px-3 py-1.5 text-[11px]">
              {lineCount.toLocaleString()} lines — expanded on request.
            </p>
          )}
          <ReactDiffViewer
            oldValue={file.oldText}
            newValue={file.newText}
            splitView={splitView}
            useDarkTheme
            hideLineNumbers={false}
            renderContent={renderContent}
            styles={{
              contentText: wrap
                ? { whiteSpace: "pre-wrap" }
                : { whiteSpace: "pre", lineBreak: "normal", wordBreak: "normal" },
              diffContainer: wrap
                ? { fontSize: "var(--text-ui)" }
                : { fontSize: "var(--text-ui)", width: "max-content", minWidth: "100%", tableLayout: "auto" },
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

import { useRef, useState } from "react";
import type { ClipboardEvent, KeyboardEvent } from "react";
import {
  FileCode2,
  ImagePlus,
  Loader2,
  Mic,
  Plus,
  Send,
  ShieldAlert,
  Square,
  Wallet,
  X,
} from "lucide-react";

import { ContextFilesDialog } from "@/components/chat/ContextFilesDialog";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ModelPicker } from "@/components/chat/ModelPicker";
import { Textarea } from "@/components/ui/textarea";
import { useSpeechRecognition } from "@/hooks/useSpeechRecognition";
import { formatUsd } from "@/lib/cost";
import * as ipc from "@/lib/ipc";
import type { AttachmentInput } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useChatStore } from "@/store/useChatStore";
import { useContextStore } from "@/store/useContextStore";
import { useLayoutStore } from "@/store/useLayoutStore";

const MAX_ATTACHMENTS_PER_MESSAGE = 4;

// Mirrors `ALLOWED_ATTACHMENT_MIME_TYPES` in src-tauri/src/constants.rs — a
// paste can carry a type the backend would reject (e.g. image/bmp), so this
// is checked before the file even reaches the picker's shared code path.
const SUPPORTED_IMAGE_MIME_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

// Some screenshot tools (several on Linux) put the saved file's absolute
// path on the clipboard as plain text rather than the image bytes — a
// paste then has no `kind: "file"` item to find at all. Filenames commonly
// carry spaces (GNOME Screenshot's own default names do: "Screenshot from
// 2026-08-27 05-50-26.png"), so this only rules out newlines — a single
// line, starting with `/`, ending in a supported extension. This is a
// plain shape check on the pasted text, not proof the file exists; the
// backend (`readImageFileByPath`) is the one that actually confirms it's
// real, so a false-positive match just costs one failed read, not a wrong
// attachment.
const IMAGE_PATH_PATTERN = /^\/[^\n\r]*\.(png|jpe?g|webp|gif)$/i;

/**
 * Pulls an image file path out of a paste that carries no real image
 * bytes. Checks `text/plain` first, then `text/uri-list` — copying a file
 * from a file manager (rather than a plain text string) commonly populates
 * only the latter, as one or more `file://` URIs, one per line, with the
 * path percent-encoded.
 */
function extractImagePath(clipboardData: DataTransfer): string | null {
  const plain = clipboardData.getData("text/plain").trim();
  if (IMAGE_PATH_PATTERN.test(plain)) return plain;

  const uriList = clipboardData.getData("text/uri-list").trim();
  for (const line of uriList.split(/\r\n|\r|\n/)) {
    const uri = line.trim();
    if (!uri || uri.startsWith("#")) continue; // Comment lines per the URI list format.
    if (!uri.startsWith("file://")) continue;
    let path: string;
    try {
      path = decodeURIComponent(uri.slice("file://".length));
    } catch {
      continue; // Malformed percent-encoding — not a path this can use.
    }
    if (IMAGE_PATH_PATTERN.test(path)) return path;
  }

  return null;
}

/**
 * §20: multi-line input. Plain Enter sends, Shift+Enter (or Ctrl/Cmd+Enter)
 * inserts a newline — the common chat-app convention.
 *
 * The plus icon inside the input and `@` open a project context picker;
 * chosen files show as chips and go with this message only. The draft and
 * context files feed `useContextStore`, which previews context and
 * token usage before sending. Model and repair limits stay in Settings so
 * this composer remains focused on the request.
 *
 * The image icon opens the OS file picker for a design screenshot or
 * mockup — sent as a vision content block alongside the text to whichever
 * model is selected. Local-only state (`pendingImages`): nothing is
 * persisted until the message is actually sent.
 */
interface ComposerProps {
  projectId: number;
  conversationId: number | null;
  discoveryEnabled: boolean;
  isStreaming: boolean;
  disabledReason: string | null;
  onSend: (content: string, contextPaths: string[], attachments: AttachmentInput[]) => Promise<boolean>;
  onStop: () => Promise<boolean>;
  variant?: "hero" | "docked";
}

interface PendingImage {
  fileName: string;
  mimeType: string;
  dataBase64: string;
  previewUrl: string;
}

/** Edit steps kept for undo. Enough for a long message, bounded so a
 *  dictation session cannot grow it without limit. */
const UNDO_LIMIT = 100;

export function Composer({
  projectId,
  conversationId,
  discoveryEnabled,
  isStreaming,
  disabledReason,
  onSend,
  onStop,
  variant = "docked",
}: ComposerProps) {
  const [value, setValue] = useState("");
  /** Edit history for Ctrl+Z / Ctrl+Shift+Z, which a controlled textarea loses. */
  const undoStack = useRef<string[]>([]);
  const redoStack = useRef<string[]>([]);
  const [contextOpen, setContextOpen] = useState(false);
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  const [pickingImage, setPickingImage] = useState(false);
  const [attachError, setAttachError] = useState<string | null>(null);
  const openAppSettings = useLayoutStore((s) => s.openAppSettings);
  const setDraft = useContextStore((s) => s.setDraft);
  const contextFiles = useContextStore((s) => s.contextFiles);
  const addContextFiles = useContextStore((s) => s.addContextFiles);
  const removeContextFile = useContextStore((s) => s.removeContextFile);
  const clearContextFiles = useContextStore((s) => s.clearContextFiles);
  const unavailable = useContextStore((s) => s.unavailable);
  const budgetWarning = useChatStore((s) => s.budgetWarning);
  const dismissBudgetWarning = useChatStore((s) => s.dismissBudgetWarning);
  const sendError = useChatStore((s) => s.messageError);
  const chatError = useChatStore((s) => s.messageError ?? s.streamError ?? s.conversationError);
  const sending = useChatStore((s) => s.sending);
  const stopping = useChatStore((s) => s.stopping);
  const dismissError = useChatStore((s) => s.dismissError);
  const providerNotice = useChatStore((s) => s.providerNotice);
  const dismissProviderNotice = useChatStore((s) => s.dismissProviderNotice);

  const disabled = disabledReason !== null;
  const canSend = !disabled && !isStreaming && !sending && value.trim().length > 0;
  const speech = useSpeechRecognition();

  function handleChange(next: string) {
    remember(value);
    setValue(next);
    setDraft(projectId, conversationId, next);
  }

  /**
   * Record a value the user can come back to.
   *
   * The textarea is controlled from React state, so the browser's own undo
   * stack is discarded on every re-render and Ctrl+Z does nothing. This keeps
   * a small history instead, coalescing runs of typing: a new entry is only
   * pushed when the edit is a jump rather than another character, so undo
   * steps back a word or a paste, not one letter.
   */
  function remember(previous: string) {
    redoStack.current = [];
    const history = undoStack.current;
    const last = history[history.length - 1];
    if (last === previous) return;
    const continuous =
      last !== undefined &&
      Math.abs(previous.length - last.length) <= 1 &&
      (previous.startsWith(last) || last.startsWith(previous));
    if (continuous) {
      history[history.length - 1] = previous;
    } else {
      history.push(previous);
      if (history.length > UNDO_LIMIT) history.shift();
    }
  }

  function undo() {
    const previous = undoStack.current.pop();
    if (previous === undefined) return;
    redoStack.current.push(value);
    setValue(previous);
    setDraft(projectId, conversationId, previous);
    speech.syncText(previous);
  }

  function redo() {
    const next = redoStack.current.pop();
    if (next === undefined) return;
    undoStack.current.push(value);
    setValue(next);
    setDraft(projectId, conversationId, next);
    speech.syncText(next);
  }

  /**
   * The user editing the box by hand. While dictation is running this also
   * resyncs the recogniser's committed transcript, so the next interim result
   * appends to what they typed instead of overwriting it.
   */
  function handleTyping(next: string) {
    speech.syncText(next);
    handleChange(next);
  }

  /**
   * A dictation update. The transcript arrives several times a second, so the
   * textarea is updated immediately but the project-context preview — a
   * project-wide scan — is left alone until dictation stops. Otherwise every
   * interim result pushes the debounce out and the scan lands exactly when the
   * user stops speaking.
   */
  function handleDictation(next: string) {
    setValue(next);
  }

  async function handleSend() {
    if (!canSend) return;
    if (speech.listening) speech.stop();
    const attachments: AttachmentInput[] = pendingImages.map((image) => ({
      mimeType: image.mimeType,
      dataBase64: image.dataBase64,
    }));
    const accepted = await onSend(value.trim(), contextFiles, attachments);
    if (!accepted) return;
    setValue("");
    clearContextFiles();
    setDraft(projectId, conversationId, "");
    setPendingImages([]);
  }

  function addPendingImage(image: PendingImage) {
    setPendingImages((prev) => [...prev, image]);
  }

  /** Room left for another attachment, or an explanation of why there isn't. */
  function checkAttachmentRoom(): boolean {
    if (pendingImages.length >= MAX_ATTACHMENTS_PER_MESSAGE) {
      setAttachError(`You can attach up to ${MAX_ATTACHMENTS_PER_MESSAGE} images per message.`);
      return false;
    }
    setAttachError(null);
    return true;
  }

  function addPickedImage(picked: ipc.PickedImage) {
    addPendingImage({
      fileName: picked.fileName,
      mimeType: picked.mimeType,
      dataBase64: picked.dataBase64,
      previewUrl: `data:${picked.mimeType};base64,${picked.dataBase64}`,
    });
  }

  async function pickImage() {
    if (!checkAttachmentRoom()) return;
    setPickingImage(true);
    try {
      const picked = await ipc.pickImageFile();
      if (picked) addPickedImage(picked);
    } catch (e) {
      setAttachError(ipc.describeError(e));
    } finally {
      setPickingImage(false);
    }
  }

  /**
   * A pasted path that looks like an image — read it from disk and attach
   * it the normal way. Silently leaves the paste as plain text if the path
   * doesn't actually resolve to a readable, supported image, since it may
   * just be an ordinary line of text that happens to look path-like.
   */
  async function attachImageByPath(path: string) {
    try {
      const picked = await ipc.readImageFileByPath(path);
      if (picked) addPickedImage(picked);
      else handleChange(value ? `${value}\n${path}` : path);
    } catch {
      handleChange(value ? `${value}\n${path}` : path);
    }
  }

  function removePendingImage(index: number) {
    setPendingImages((prev) => prev.filter((_, i) => i !== index));
  }

  /**
   * Ctrl/Cmd+V with an image on the clipboard (a screenshot tool's output,
   * or a copied image from anywhere) attaches it the same way the file
   * picker does — a thumbnail chip, never the OS's own textual
   * representation of the file (its path) landing in the message body.
   * Text pastes are untouched; this only intercepts when the clipboard
   * actually carries image data.
   */
  function handlePaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    if (disabled) return;
    const clipboardData = event.clipboardData;
    if (!clipboardData) return;

    // `DataTransferItemList` is the standard way to read a paste, but not
    // every WebKit build reports image items through it the same way
    // Chromium does — `clipboardData.files` is the fallback every engine
    // agrees on, so a build that only populates `files` still works.
    const itemFiles = Array.from(clipboardData.items ?? [])
      .filter((item) => item.kind === "file" && SUPPORTED_IMAGE_MIME_TYPES.includes(item.type))
      .map((item) => item.getAsFile())
      .filter((file): file is File => file !== null);
    const listFiles = Array.from(clipboardData.files ?? []).filter((file) =>
      SUPPORTED_IMAGE_MIME_TYPES.includes(file.type),
    );
    const seen = new Set<File>();
    const imageFiles = [...itemFiles, ...listFiles].filter((file) => {
      if (seen.has(file)) return false;
      seen.add(file);
      return true;
    });

    if (imageFiles.length === 0) {
      // No real image bytes on the clipboard — if the pasted text looks
      // like a path to one, ask the backend to read that file instead of
      // letting the raw path land in the message as text. A file copied
      // from a file manager (as opposed to a plain text string) often
      // arrives as a `text/uri-list` (`file:///…`) rather than
      // `text/plain`, so both are checked.
      const path = extractImagePath(clipboardData);
      if (path && checkAttachmentRoom()) {
        event.preventDefault();
        void attachImageByPath(path);
      }
      return; // Otherwise, let normal text paste through.
    }
    event.preventDefault();

    for (const file of imageFiles) {
      if (!checkAttachmentRoom()) break;
      const mimeType = file.type;
      const reader = new FileReader();
      reader.onload = () => {
        const result = reader.result;
        if (typeof result !== "string") return;
        const dataBase64 = result.slice(result.indexOf(",") + 1);
        addPendingImage({
          fileName: `pasted-image-${Date.now()}.${mimeType.split("/")[1] ?? "png"}`,
          mimeType,
          dataBase64,
          previewUrl: result,
        });
      };
      reader.onerror = () => setAttachError("The pasted image could not be read.");
      reader.readAsDataURL(file);
    }
  }

  function toggleDictation() {
    if (speech.listening) {
      speech.stop();
      // Dictation deferred the context preview to keep the transcript
      // responsive; commit the finished text once, here.
      setDraft(projectId, conversationId, value);
      return;
    }
    speech.start(value, handleDictation);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    // Ctrl+Z / Ctrl+Shift+Z (Cmd on macOS). Handled here because a controlled
    // textarea has no browser undo stack left to fall back on.
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "z") {
      event.preventDefault();
      if (event.shiftKey) redo();
      else undo();
      return;
    }
    // Ctrl+Y is the other redo people reach for on Windows.
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "y") {
      event.preventDefault();
      redo();
      return;
    }
    if (event.key === "@" && !disabled) {
      // `@` at the start of a word opens the picker (U5), Codex-style.
      const { selectionStart, value: text } = event.currentTarget;
      const before = selectionStart > 0 ? text[selectionStart - 1] : " ";
      if (/\s/.test(before)) {
        event.preventDefault();
        setContextOpen(true);
      }
      return;
    }
    if (event.key !== "Enter") return;
    if (event.shiftKey) return; // Shift+Enter falls through and inserts a newline.
    event.preventDefault();
    void handleSend();
  }

  return (
    <div className={cn("shrink-0", variant === "docked" ? "px-4 pt-2 pb-4" : "w-full")}>
      <div className="mx-auto max-w-[var(--transcript-width)] space-y-2">
        {budgetWarning && (
          <div className="border-warning/40 bg-warning/10 text-warning flex items-center gap-2 rounded-md border px-2 py-1.5 text-ui">
            <Wallet className="size-3.5 shrink-0" strokeWidth={1.5} />
            <span className="min-w-0 flex-1">
              {formatUsd(budgetWarning.spentUsd)} of today&apos;s {formatUsd(budgetWarning.limitUsd)} budget
              is spent — 80 % reached.
            </span>
            <button type="button" onClick={dismissBudgetWarning} aria-label="Dismiss budget warning" className="shrink-0">
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
        )}

        {chatError && (
          <div
            role="alert"
            className="border-destructive/40 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui"
          >
            <span className="min-w-0 flex-1 break-words">{chatError}</span>
            {sendError && value.trim() && !isStreaming && (
              <Button size="sm" variant="ghost" className="h-6 shrink-0" disabled={sending} onClick={() => void handleSend()}>
                Retry
              </Button>
            )}
            <button type="button" onClick={dismissError} aria-label="Dismiss error" className="shrink-0">
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
        )}
        {providerNotice && (
          <div className="border-border bg-muted text-muted-foreground flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui">
            <span className="min-w-0 flex-1 break-words">{providerNotice}</span>
            <button type="button" onClick={dismissProviderNotice} aria-label="Dismiss provider notice" className="shrink-0"><X className="size-3.5" /></button>
          </div>
        )}

        {speech.error && (
          <div
            role="alert"
            className="border-destructive/40 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui"
          >
            <span className="min-w-0 flex-1 break-words">{speech.error}</span>
          </div>
        )}

        {attachError && (
          <div
            role="alert"
            className="border-destructive/40 bg-destructive/10 text-destructive flex items-start gap-2 rounded-md border px-2 py-1.5 text-ui"
          >
            <span className="min-w-0 flex-1 break-words">{attachError}</span>
            <button type="button" onClick={() => setAttachError(null)} aria-label="Dismiss error" className="shrink-0">
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
        )}

        {unavailable && (
          <div
            className="border-warning/40 bg-warning/10 text-warning flex w-full items-center gap-2 rounded-md border px-2 py-1.5 text-left text-ui"
            title={unavailable}
          >
            <ShieldAlert className="size-3.5 shrink-0" strokeWidth={1.5} />
            Discovery unavailable — selected context only.
          </div>
        )}

        <div className={cn(
          "border-border bg-composer rounded-lg border p-2 transition-colors",
          "focus-within:border-ring/70",
          variant === "hero" && "bg-card",
        )}>
        {contextFiles.length > 0 && (
          <ul className="flex flex-wrap gap-1.5 px-1 pt-1" aria-label="Selected context files">
            {contextFiles.map((path) => (
              <li
                key={path}
                className="border-border bg-muted text-foreground flex items-center gap-1 rounded-md border px-2 py-0.5 font-mono text-xs"
                title={path}
              >
                <FileCode2 className="size-3 shrink-0" strokeWidth={1.5} />
                <span className="max-w-64 truncate">{path}</span>
                <button
                  type="button"
                  onClick={() => removeContextFile(path)}
                  aria-label={`Remove ${path} from context`}
                  className="text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3" strokeWidth={1.5} />
                </button>
              </li>
            ))}
          </ul>
        )}

        {pendingImages.length > 0 && (
          <ul className="flex flex-wrap gap-2 px-1 pt-1" aria-label="Attached images">
            {pendingImages.map((image, index) => (
              <li key={`${image.fileName}-${index}`} className="group relative">
                <img
                  src={image.previewUrl}
                  alt={image.fileName}
                  title={image.fileName}
                  className="border-border size-14 rounded-md border object-cover"
                />
                <button
                  type="button"
                  onClick={() => removePendingImage(index)}
                  aria-label={`Remove ${image.fileName}`}
                  className="bg-background text-foreground border-border absolute -top-1.5 -right-1.5 grid size-4.5 place-items-center rounded-full border opacity-0 transition-opacity group-hover:opacity-100"
                >
                  <X className="size-3" strokeWidth={1.5} />
                </button>
              </li>
            ))}
          </ul>
        )}

        <div className="relative mt-1">
          <Textarea
            value={value}
            onChange={(e) => handleTyping(e.target.value)}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            disabled={disabled}
            rows={variant === "hero" ? 6 : 5}
            // `field-sizing-content` on the base Textarea grows the box with
            // what is typed; these bound it. The floor is five lines rather
            // than two because a pasted prompt used to land in a box too
            // short to read it back in, and the ceiling leaves the transcript
            // most of the pane while still showing a long prompt at a glance.
            className="scrollbar-visible max-h-80 min-h-28 overflow-y-auto border-0 bg-transparent px-2 py-2 pb-3 text-sm shadow-none focus-visible:border-transparent focus-visible:ring-0"
            placeholder={
              disabledReason ??
              (discoveryEnabled
                ? "Ask for a change… (Enter to send, Shift+Enter for a new line, @ to add context)"
                : "Ask for a change… (@ or the + to add files to context)")
            }
            aria-label="Message"
          />
        </div>

        <div className="flex min-h-8 items-center gap-1 px-1">
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                size="icon"
                variant="ghost"
                className="text-muted-foreground hover:text-foreground size-7"
                disabled={disabled || pickingImage}
                aria-label="Add files or an image"
                title="Add files or an image"
              >
                {pickingImage ? (
                  <Loader2 className="size-4 animate-spin" strokeWidth={1.5} />
                ) : (
                  <Plus className="size-4" strokeWidth={1.5} />
                )}
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" side="top" className="w-44">
              <DropdownMenuItem onSelect={() => setContextOpen(true)}>
                <FileCode2 className="size-4" strokeWidth={1.5} />
                Select files
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={pendingImages.length >= MAX_ATTACHMENTS_PER_MESSAGE}
                onSelect={() => void pickImage()}
              >
                <ImagePlus className="size-4" strokeWidth={1.5} />
                Attach image
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>

          <ComposerIconButton
            label={speech.listening ? "Stop voice input" : "Start voice input"}
            icon={Mic}
            disabled={disabled || !speech.supported}
            active={speech.listening}
            onClick={toggleDictation}
          />

          <ModelPicker disabled={disabled} />

          {isStreaming ? (
            <Button size="sm" variant="outline" className="ml-auto h-7" disabled={stopping} onClick={() => void onStop()}>
              <Square className="size-3.5" strokeWidth={1.5} />
              {stopping ? "Stopping…" : "Stop"}
            </Button>
          ) : (
            <Button size="sm" className="ml-auto h-7" onClick={() => void handleSend()} disabled={!canSend}>
              <Send className="size-3.5" strokeWidth={1.5} />
              {sending ? "Sending…" : "Send"}
            </Button>
          )}
        </div>
        </div>

        {!discoveryEnabled && !disabledReason && (
          <p className="text-muted-foreground text-xs">
            Discovery is off for this project — add the files you want included as context.
          </p>
        )}
        {disabledReason && (
          <div className="flex items-center justify-between gap-3 text-ui">
            <p className="text-muted-foreground">{disabledReason}</p>
            <Button size="sm" variant="outline" onClick={() => openAppSettings("provider")}>
              Connect AI
            </Button>
          </div>
        )}
      </div>

      <ContextFilesDialog
        open={contextOpen}
        onOpenChange={setContextOpen}
        projectId={projectId}
        selectedPaths={contextFiles}
        onAdd={addContextFiles}
      />
    </div>
  );
}

function ComposerIconButton({
  label,
  icon: Icon,
  iconClassName,
  disabled,
  active = false,
  onClick,
}: {
  label: string;
  icon: typeof Mic;
  iconClassName?: string;
  disabled: boolean;
  active?: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      size="icon"
      variant="ghost"
      className={cn(
        "text-muted-foreground hover:text-foreground size-7",
        active && "text-destructive hover:text-destructive animate-pulse",
      )}
      disabled={disabled}
      onClick={onClick}
      aria-label={label}
      title={label}
    >
      <Icon className={cn("size-4", iconClassName)} strokeWidth={1.5} />
    </Button>
  );
}

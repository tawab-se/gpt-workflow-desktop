import { useCallback, useEffect, useRef, useState } from "react";

/**
 * Live dictation via the browser's built-in Web Speech API — no npm
 * package, no API key, no cost. `continuous: true` + `interimResults: true`
 * is what makes this type as the user speaks rather than waiting for them
 * to stop; every `result` event replaces the in-progress phrase with the
 * engine's latest guess for it, and a phrase is appended to `committed`
 * once the engine marks it final.
 *
 * Engine support is Chromium-only: it works in a WebView2-based Tauri build
 * (Windows) and in Chrome, but not in WebKitGTK (Linux) or WKWebView
 * (macOS) — those simply have no `SpeechRecognition` global. `supported`
 * reflects that so callers can disable the mic button with an explanation
 * instead of it silently doing nothing.
 */

type SpeechRecognitionResultLike = {
  isFinal: boolean;
  0: { transcript: string };
};

type SpeechRecognitionEventLike = {
  resultIndex: number;
  results: ArrayLike<SpeechRecognitionResultLike>;
};

interface SpeechRecognitionLike extends EventTarget {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  start: () => void;
  stop: () => void;
  onresult: ((event: SpeechRecognitionEventLike) => void) | null;
  onerror: ((event: { error: string }) => void) | null;
  onend: (() => void) | null;
}

type SpeechRecognitionCtor = new () => SpeechRecognitionLike;

function getSpeechRecognitionCtor(): SpeechRecognitionCtor | null {
  const w = window as unknown as {
    SpeechRecognition?: SpeechRecognitionCtor;
    webkitSpeechRecognition?: SpeechRecognitionCtor;
  };
  return w.SpeechRecognition ?? w.webkitSpeechRecognition ?? null;
}

export function useSpeechRecognition() {
  const [supported] = useState(() => getSpeechRecognitionCtor() !== null);
  const [listening, setListening] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const recognitionRef = useRef<SpeechRecognitionLike | null>(null);
  const committedRef = useRef("");
  const onUpdateRef = useRef<((text: string) => void) | null>(null);
  /** True between the user pressing the mic and pressing it again. The engine
   * ends a session on its own after silence, so this is what distinguishes
   * "the user is done" from "the engine gave up and must be restarted". */
  const wantsListeningRef = useRef(false);
  /** Rebuilds and starts a recognizer; kept in a ref so `onend` can restart. */
  const restartRef = useRef<(() => void) | null>(null);
  /** Guards against a tight restart loop if the engine fails immediately. */
  const lastRestartRef = useRef(0);

  useEffect(() => {
    return () => {
      wantsListeningRef.current = false;
      recognitionRef.current?.stop();
    };
  }, []);

  const start = useCallback(
    (baseText: string, onUpdate: (text: string) => void) => {
      const Ctor = getSpeechRecognitionCtor();
      if (!Ctor) {
        setError("Voice input isn't supported in this browser.");
        return;
      }

      setError(null);
      // The prefix already in the box, kept as-is; dictation only ever
      // appends after it, in place, rather than replacing it.
      committedRef.current = baseText;
      onUpdateRef.current = onUpdate;
      wantsListeningRef.current = true;

      /** Builds a fresh recognizer and starts it. The engine ends a session
       * by itself after silence, so this runs again from `onend` for as long
       * as the user still wants to dictate. */
      const launch = () => {
        const recognition = new Ctor();
        recognition.continuous = true;
        recognition.interimResults = true;
        recognition.lang = navigator.language || "en-US";

        recognition.onresult = (event) => {
          let interim = "";
          for (let i = event.resultIndex; i < event.results.length; i++) {
            const result = event.results[i];
            const transcript = result[0].transcript;
            if (result.isFinal) {
              const needsSpace =
                committedRef.current.length > 0 &&
                !committedRef.current.endsWith(" ");
              committedRef.current += (needsSpace ? " " : "") + transcript.trim();
            } else {
              interim += transcript;
            }
          }
          const needsSpace =
            interim.length > 0 &&
            committedRef.current.length > 0 &&
            !committedRef.current.endsWith(" ");
          onUpdateRef.current?.(committedRef.current + (needsSpace ? " " : "") + interim);
        };

        recognition.onerror = (event) => {
          // "no-speech" and "aborted" fire routinely (silence, or our own
          // stop()) — not real failures worth surfacing to the user.
          if (event.error === "no-speech" || event.error === "aborted") return;
          // A permission or device failure cannot be recovered by restarting.
          if (event.error === "not-allowed" || event.error === "audio-capture") {
            wantsListeningRef.current = false;
          }
          setError(`Voice input error: ${event.error}`);
        };

        recognition.onend = () => {
          recognitionRef.current = null;
          // The engine stops on its own after a stretch of silence. While the
          // user still wants to dictate, start a new session immediately so
          // speech never lands on a dead recognizer. The elapsed-time guard
          // stops a failing engine from spinning in a tight restart loop.
          if (wantsListeningRef.current) {
            const now = Date.now();
            if (now - lastRestartRef.current > 400) {
              lastRestartRef.current = now;
              try {
                restartRef.current?.();
                return;
              } catch {
                // Fall through and settle as stopped.
              }
            }
          }
          wantsListeningRef.current = false;
          setListening(false);
        };

        recognitionRef.current = recognition;
        recognition.start();
      };

      restartRef.current = launch;
      setListening(true);
      launch();
    },
    [],
  );

  const stop = useCallback(() => {
    // Mark intent first so `onend` settles instead of restarting.
    wantsListeningRef.current = false;
    recognitionRef.current?.stop();
    setListening(false);
  }, []);

  /**
   * Keeps the committed transcript in step with the textarea when the user
   * edits it mid-dictation, so their typing is not overwritten by the next
   * interim result.
   */
  const syncText = useCallback((text: string) => {
    if (wantsListeningRef.current) committedRef.current = text;
  }, []);

  return { supported, listening, error, start, stop, syncText };
}

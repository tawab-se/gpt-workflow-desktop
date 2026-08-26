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

  useEffect(() => {
    return () => recognitionRef.current?.stop();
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
              !/\s$/.test(committedRef.current);
            committedRef.current += (needsSpace ? " " : "") + transcript.trim();
          } else {
            interim += transcript;
          }
        }
        const needsSpace =
          interim.length > 0 &&
          committedRef.current.length > 0 &&
          !/\s$/.test(committedRef.current);
        onUpdateRef.current?.(committedRef.current + (needsSpace ? " " : "") + interim);
      };

      recognition.onerror = (event) => {
        // "no-speech" and "aborted" fire routinely (silence, or our own
        // stop()) — not real failures worth surfacing to the user.
        if (event.error !== "no-speech" && event.error !== "aborted") {
          setError(`Voice input error: ${event.error}`);
        }
      };

      recognition.onend = () => {
        setListening(false);
        recognitionRef.current = null;
      };

      recognitionRef.current = recognition;
      setListening(true);
      recognition.start();
    },
    [],
  );

  const stop = useCallback(() => {
    recognitionRef.current?.stop();
  }, []);

  return { supported, listening, error, start, stop };
}

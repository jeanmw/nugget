import { useEffect, useRef } from "react";

/**
 * Register a global keyboard chord. Mac Cmd maps to ⌘ (metaKey), on
 * Windows/Linux it maps to Ctrl. Chord syntax is space- or plus-separated
 * lowercase tokens, e.g. "cmd+,", "cmd+/", "cmd+1", "cmd+\\".
 *
 * Reserved chords (do not duplicate consumers without coordinating):
 *   cmd+,           → Settings
 *   cmd+/           → Help
 *   cmd+1..cmd+4    → review-page tabs (Phase B.1)
 *   cmd+\           → ask bar collapse/expand (review + live)
 */
export function useShortcut(
  chord: string,
  handler: (event: KeyboardEvent) => void,
): void {
  const handlerRef = useRef(handler);
  handlerRef.current = handler;

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (matchChord(event, chord)) {
        event.preventDefault();
        handlerRef.current(event);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [chord]);
}

function matchChord(event: KeyboardEvent, chord: string): boolean {
  const tokens = chord.toLowerCase().split(/[+\s]/).filter(Boolean);
  if (tokens.length === 0) return false;
  const key = tokens[tokens.length - 1]!;
  const wantsCmd = tokens.includes("cmd") || tokens.includes("meta");
  const wantsShift = tokens.includes("shift");
  const wantsAlt = tokens.includes("alt") || tokens.includes("option");
  const isMac =
    typeof navigator !== "undefined" && /Mac|iPhone|iPad/i.test(navigator.platform);
  const cmdPressed = isMac ? event.metaKey : event.ctrlKey;
  return (
    event.key.toLowerCase() === key &&
    cmdPressed === wantsCmd &&
    event.shiftKey === wantsShift &&
    event.altKey === wantsAlt
  );
}

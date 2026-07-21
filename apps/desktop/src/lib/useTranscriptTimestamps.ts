import { useCallback, useState } from "react";

/** Shared by the live and review transcript views so one preference governs
 *  both surfaces. Default ON (timestamps were requested repeatedly); the value
 *  "0" is the explicit opt-out, so a missing/unreadable key renders stamps. */
const STORAGE_KEY = "nugget.transcriptTimestamps";

export function useTranscriptTimestamps(): [boolean, () => void] {
  const [enabled, setEnabled] = useState(() => {
    try {
      return window.localStorage.getItem(STORAGE_KEY) !== "0";
    } catch {
      return true;
    }
  });
  const toggle = useCallback(() => {
    setEnabled((v) => {
      const next = !v;
      try {
        window.localStorage.setItem(STORAGE_KEY, next ? "1" : "0");
      } catch {
        /* localStorage unavailable — preference simply won't persist */
      }
      return next;
    });
  }, []);
  return [enabled, toggle];
}

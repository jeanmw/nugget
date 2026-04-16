import { create } from "zustand";
import type { Nudge, Session, Utterance } from "@/lib/types";

interface SessionState {
  current: Session | null;
  utterances: Utterance[];
  nudges: Nudge[];
  activeNudge: Nudge | null;
  elapsedSec: number;
  setCurrent: (session: Session | null) => void;
  appendUtterance: (u: Utterance) => void;
  pushNudge: (n: Nudge) => void;
  clearActiveNudge: () => void;
  tick: (seconds: number) => void;
  reset: () => void;
}

export const useSessionStore = create<SessionState>((set) => ({
  current: null,
  utterances: [],
  nudges: [],
  activeNudge: null,
  elapsedSec: 0,
  setCurrent: (session) => set({ current: session }),
  appendUtterance: (u) =>
    set((s) => ({ utterances: [...s.utterances, u] })),
  pushNudge: (n) =>
    set((s) => ({ nudges: [...s.nudges, n], activeNudge: n })),
  clearActiveNudge: () => set({ activeNudge: null }),
  tick: (seconds) => set({ elapsedSec: seconds }),
  reset: () =>
    set({
      current: null,
      utterances: [],
      nudges: [],
      activeNudge: null,
      elapsedSec: 0,
    }),
}));

import { describe, it, expect } from "vitest";
import { mergeTranscript } from "./LiveSession";
import { appendFinalLine, annotateNudgedLines } from "@/lib/transcript";
import type { TranscriptLine, UtteranceEvent } from "@/lib/transcript";
import type { SessionDetail } from "@/lib/types";

describe("mergeTranscript", () => {
  it("dedupes transcript lines by id", () => {
    const a = [{ id: "u1", text: "hi" }] as TranscriptLine[];
    const b = [
      { id: "u1", text: "hi" },
      { id: "u2", text: "yo" },
    ] as TranscriptLine[];
    expect(mergeTranscript(a, b).map((l) => l.id)).toEqual(["u1", "u2"]);
  });

  it("preserves existing order and appends new incoming lines", () => {
    const a = [
      { id: "u1", text: "first" },
      { id: "u2", text: "second" },
    ] as TranscriptLine[];
    const b = [{ id: "u3", text: "third" }] as TranscriptLine[];
    expect(mergeTranscript(a, b).map((l) => l.id)).toEqual(["u1", "u2", "u3"]);
  });

  it("lets incoming win on conflict (same id, different content)", () => {
    const a = [{ id: "u1", text: "stale" }] as TranscriptLine[];
    const b = [{ id: "u1", text: "fresh" }] as TranscriptLine[];
    const merged = mergeTranscript(a, b);
    expect(merged).toHaveLength(1);
    expect(merged[0]?.text).toBe("fresh");
  });

  it("returns existing untouched when incoming is empty", () => {
    const a = [{ id: "u1", text: "hi" }] as TranscriptLine[];
    expect(mergeTranscript(a, [])).toEqual(a);
  });

  // Regression for the navigate-back-to-live duplicate-line bug: the live
  // listener and the hydration `getSession()` fetch are two independent,
  // unordered async effects. When the user navigates back to a still-live
  // call, a live utterance can render (via appendFinalLine) BEFORE
  // hydration resolves (via annotateNudgedLines). Both paths must derive
  // the SAME id for the same utterance so mergeTranscript's id-keyed
  // dedupe collapses them into one line regardless of arrival order.
  it("dedupes a live-arrived utterance against its later hydration, regardless of arrival order", () => {
    const utterance: UtteranceEvent = {
      speaker: "founder",
      text: "Tell me about your current workflow.",
      t_start: 12.345,
      t_end: 14.1,
      is_final: true,
    };

    // Live line arrives first (as it would on navigate-back-to-live).
    const live = appendFinalLine([], utterance);
    expect(live).toHaveLength(1);

    // Same utterance now comes back through hydration, persisted shape,
    // with a DB row id unrelated to the live-synthesized id.
    const sessionDetail = {
      utterances: [
        {
          id: 999,
          speaker: "founder",
          text: "Tell me about your current workflow.",
          tStart: 12.345,
          tEnd: 14.1,
          isFinal: true,
        },
      ],
      nudges: [],
    } as unknown as SessionDetail;
    const hydrated = annotateNudgedLines(sessionDetail);

    const merged = mergeTranscript(live, hydrated);

    expect(merged).toHaveLength(1);
    expect(merged[0]?.text).toBe("Tell me about your current workflow.");

    // Order-independence: hydration-first, live-second must also collapse.
    const mergedReverse = mergeTranscript(hydrated, live);
    expect(mergedReverse).toHaveLength(1);
  });
});

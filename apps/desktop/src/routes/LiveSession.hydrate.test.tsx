import { describe, it, expect } from "vitest";
import { mergeTranscript } from "./LiveSession";
import type { TranscriptLine } from "@/lib/transcript";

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
});

import { describe, it, expect } from "vitest";
import {
  appendFinalLine,
  hasMultipleRemotes,
  numberedCounterpart,
  isContinuationLine,
  mergeParagraphs,
  type TranscriptLine,
  type UtteranceEvent,
} from "./transcript";

let nextId = 0;

function line(
  speaker: TranscriptLine["speaker"],
  text: string,
  nudged = false,
): TranscriptLine {
  nextId += 1;
  return {
    id: `test-${nextId}`,
    speaker,
    text,
    t_start: 0,
    t_end: 1,
    is_final: true,
    nudged,
  };
}

function final(speaker: UtteranceEvent["speaker"], text: string): UtteranceEvent {
  return { speaker, text, t_start: 2, t_end: 3, is_final: true };
}

describe("remote speaker labeling", () => {
  it("multiRemote is true only once a second speaker is labeled", () => {
    expect(hasMultipleRemotes([{ remoteLabel: 1 }, { remoteLabel: 1 }])).toBe(
      false,
    );
    expect(hasMultipleRemotes([{ remoteLabel: null }, {}])).toBe(false);
    expect(hasMultipleRemotes([{ remoteLabel: 1 }, { remoteLabel: 2 }])).toBe(
      true,
    );
  });

  it("numbers the counterpart only when multi-remote and indexed", () => {
    expect(numberedCounterpart("Them", 1, false)).toBe("Them");
    expect(numberedCounterpart("Them", 2, true)).toBe("Them 2");
    expect(numberedCounterpart("Them", null, true)).toBe("Them");
  });

  it("carries remote_label from a live event onto the appended line", () => {
    const out = appendFinalLine([], {
      speaker: "prospect",
      text: "Second speaker here.",
      t_start: 2,
      t_end: 3,
      is_final: true,
      remote_label: 2,
    });
    expect(out[0]!.remoteLabel).toBe(2);
  });
});

describe("appendFinalLine", () => {
  it("appends to an empty transcript", () => {
    const out = appendFinalLine([], final("founder", "Hello there."));
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({ text: "Hello there.", nudged: false });
  });

  it("drops a same-speaker exact resend", () => {
    const prev = [line("founder", "Yeah, exactly.")];
    const out = appendFinalLine(prev, final("founder", "Yeah, exactly."));
    expect(out).toBe(prev);
  });

  it("drops a same-speaker fragment already contained in the last line", () => {
    const prev = [line("founder", "Yeah, exactly. Yeah.")];
    const out = appendFinalLine(prev, final("founder", "Yeah."));
    expect(out).toBe(prev);
  });

  it("replaces the last line with a same-speaker superset, keeping nudged", () => {
    const prev = [line("founder", "Yeah, exactly.", true)];
    const out = appendFinalLine(prev, final("founder", "Yeah, exactly. Yeah."));
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({
      speaker: "founder",
      text: "Yeah, exactly. Yeah.",
      nudged: true,
    });
  });

  it("keeps a different REMOTE's short reply contained in the last line", () => {
    // Two remote people share the coarse "prospect" speaker. A resend can
    // only come from the same diarized remote, so Them 2's contained reply
    // ("Yeah.") right after Them 1 is real conversation, not a resend — it
    // must survive, and Them 1's superset-looking line must not steal Them
    // 2's identity via the replace path either.
    const prev = [{ ...line("prospect", "Yeah, exactly. Yeah."), remoteLabel: 1 }];
    const out = appendFinalLine(prev, {
      ...final("prospect", "Yeah."),
      remote_label: 2,
    });
    expect(out).toHaveLength(2);
    expect(out[1]).toMatchObject({ text: "Yeah.", remoteLabel: 2 });

    const prev2 = [{ ...line("prospect", "Yeah."), remoteLabel: 1 }];
    const out2 = appendFinalLine(prev2, {
      ...final("prospect", "Yeah. So about pricing."),
      remote_label: 2,
    });
    expect(out2).toHaveLength(2);
    expect(out2[0]).toMatchObject({ text: "Yeah.", remoteLabel: 1 });
    expect(out2[1]).toMatchObject({
      text: "Yeah. So about pricing.",
      remoteLabel: 2,
    });
  });

  it("keeps a different speaker's short reply contained in the last line", () => {
    // Post mono-final splitting, adjacent finals are routinely different
    // speakers and short acknowledgements are common — they must not be
    // absorbed as resends.
    const prev = [line("founder", "Yeah, exactly. Yeah.")];
    const out = appendFinalLine(prev, final("prospect", "Yeah."));
    expect(out).toHaveLength(2);
    expect(out[1]).toMatchObject({ speaker: "prospect", text: "Yeah." });
  });

  it("appends rather than relabel when a different speaker's line contains the last", () => {
    const prev = [line("prospect", "Yeah.")];
    const out = appendFinalLine(prev, final("founder", "Yeah. So about pricing."));
    expect(out).toHaveLength(2);
    expect(out[0]).toMatchObject({ speaker: "prospect", text: "Yeah." });
    expect(out[1]).toMatchObject({
      speaker: "founder",
      text: "Yeah. So about pricing.",
    });
  });

  it("appends a different speaker's identical text instead of dropping it", () => {
    const prev = [line("founder", "Yeah.")];
    const out = appendFinalLine(prev, final("prospect", "Yeah."));
    expect(out).toHaveLength(2);
    expect(out[1]).toMatchObject({ speaker: "prospect", text: "Yeah." });
  });

  it("only compares against the last line", () => {
    const prev = [line("founder", "Yeah."), line("prospect", "Tell me more.")];
    const out = appendFinalLine(prev, final("founder", "Yeah."));
    expect(out).toHaveLength(3);
  });
});

describe("isContinuationLine", () => {
  const p = (
    remoteLabel: number | null,
    is_final = true,
  ): Pick<TranscriptLine, "speaker" | "remoteLabel" | "is_final"> => ({
    speaker: "prospect",
    remoteLabel,
    is_final,
  });

  it("same remote speaker continues (groups paragraphs)", () => {
    expect(isContinuationLine(p(1), p(1))).toBe(true);
  });

  it("DIFFERENT remote speaker is NOT a continuation (shows the new Them N)", () => {
    // The bug: Them 1 -> Them 2 was treated as a continuation, hiding Them 2's
    // header even though the data is correct. Must break the group.
    expect(isContinuationLine(p(1), p(2))).toBe(false);
    expect(isContinuationLine(p(2), p(3))).toBe(false);
  });

  it("founder paragraphs (both null remote) still group", () => {
    const f: Pick<TranscriptLine, "speaker" | "remoteLabel" | "is_final"> = {
      speaker: "founder",
      remoteLabel: null,
      is_final: true,
    };
    expect(isContinuationLine(f, f)).toBe(true);
  });

  it("null previous line is never a continuation", () => {
    expect(isContinuationLine(null, p(1))).toBe(false);
  });

  it("a non-final line breaks continuation", () => {
    expect(isContinuationLine(p(1), p(1, false))).toBe(false);
  });
});

describe("mergeParagraphs", () => {
  const u = (
    remoteLabel: number | null,
    text: string,
    tStart: number,
    tEnd: number,
  ): TranscriptLine => ({
    id: `${remoteLabel}-${tStart}`,
    speaker: "prospect",
    text,
    t_start: tStart,
    t_end: tEnd,
    is_final: true,
    remoteLabel,
    nudged: false,
  });

  it("merges consecutive SAME-remote utterances into one paragraph", () => {
    const out = mergeParagraphs([u(1, "Hello", 0, 1), u(1, "there", 1.2, 2)]);
    expect(out).toHaveLength(1);
    expect(out[0]!.text).toBe("Hello there");
  });

  it("does NOT merge DIFFERENT remotes (Them 1 and Them 2 stay separate)", () => {
    // The real bug: a Them 1 -> Them 2 turn was concatenated into one Them 1
    // paragraph, absorbing Them 2's text before rendering.
    const out = mergeParagraphs([u(1, "Question?", 0, 1), u(2, "Answer.", 1.2, 2)]);
    expect(out).toHaveLength(2);
    expect(out[0]!.remoteLabel).toBe(1);
    expect(out[1]!.remoteLabel).toBe(2);
    expect(out[1]!.text).toBe("Answer.");
  });

  it("does NOT merge across a pause even for the same remote", () => {
    const out = mergeParagraphs([u(1, "One", 0, 1), u(1, "Two", 5, 6)]);
    expect(out).toHaveLength(2);
  });
});

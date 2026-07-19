import { describe, it, expect } from "vitest";
import {
  appendFinalLine,
  hasMultipleRemotes,
  numberedCounterpart,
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

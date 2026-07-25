import { describe, it, expect } from "vitest";
import { toDigest } from "./reportDigest";
import {
  customAudit as custom,
  discoveryAudit as discovery,
  flexAudit as flex,
  fundraisingAudit as fundraising,
  salesAudit as sales,
} from "@/test/auditFixtures";

describe("toDigest", () => {
  it("takes the big picture from the audit headline", () => {
    expect(toDigest(discovery()).bigPicture).toBe(
      "You got real evidence but never tested willingness to pay.",
    );
  });

  it("splits highlights into wins and improvements by kind", () => {
    const d = toDigest(discovery());
    expect(d.wins.map((b) => b.text)).toEqual([
      "You anchored on a real past incident.",
    ]);
    expect(d.improvements.map((b) => b.text)).toEqual([
      "You took a hypothetical as proof of demand.",
    ]);
  });

  it("carries the supporting quote on each bullet", () => {
    expect(toDigest(discovery()).wins[0]!.quote).toBe(
      "we lost two days in March re-keying it",
    );
  });

  it("turns commentary into detail bullets rather than a paragraph", () => {
    expect(toDigest(discovery()).wins[0]!.detail).toEqual([
      "This was your best moment.",
      "It grounded the pain in fact.",
    ]);
  });

  it("reads ask-next-time from recommendedNextQuestions in discovery", () => {
    expect(toDigest(discovery()).askNextTime).toEqual([
      "Walk me through the last time this broke.",
    ]);
  });

  it("reads ask-next-time from recommendedNextQuestions in sales", () => {
    expect(toDigest(sales()).askNextTime).toEqual(["Who signs off on this?"]);
  });

  it("reads ask-next-time from recommendedNextQuestions in fundraising", () => {
    expect(toDigest(fundraising()).askNextTime).toEqual([
      "What would you need to see to lead?",
    ]);
  });

  it("reads ask-next-time from recommendedNextSteps in custom", () => {
    expect(toDigest(custom()).askNextTime).toEqual(["Ask who owns the budget."]);
  });

  it("reads ask-next-time from recommendedNextSteps in flex", () => {
    expect(toDigest(flex()).askNextTime).toEqual(["Send the spec by Friday."]);
  });

  it("builds flex wins and improvements from observations", () => {
    const d = toDigest(flex());
    expect(d.wins.map((b) => b.text)).toEqual([
      "You turned a fuzzy thread into a concrete tactic.",
    ]);
    expect(d.improvements.map((b) => b.text)).toEqual([
      "You ceded the strategic framing.",
    ]);
  });

  it("excludes neutral flex observations from the digest", () => {
    const texts = toDigest(flex())
      .wins.concat(toDigest(flex()).improvements)
      .map((b) => b.text);
    expect(texts).not.toContain("The call ran long.");
  });

  it("exposes no scores, for any mode", () => {
    for (const audit of [discovery(), sales(), fundraising(), custom(), flex()]) {
      expect(Object.keys(toDigest(audit)).sort()).toEqual([
        "askNextTime",
        "bigPicture",
        "improvements",
        "wins",
      ]);
    }
  });

  it("survives an audit with no highlights", () => {
    const d = toDigest(discovery({ highlights: [] }));
    expect(d.wins).toEqual([]);
    expect(d.improvements).toEqual([]);
    expect(d.bigPicture).not.toBe("");
  });
});

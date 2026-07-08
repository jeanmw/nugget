import { describe, it, expect } from "vitest";
import { canResumeFromReport } from "./ReviewSession";

const FIFTEEN_MIN_MS = 15 * 60 * 1000;

describe("canResumeFromReport", () => {
  it("returns true for a complete session that ended recently", () => {
    const now = Date.parse("2026-07-07T12:10:00Z");
    const endedAt = "2026-07-07T12:05:00Z";
    expect(canResumeFromReport("complete", endedAt, now)).toBe(true);
  });

  it("returns false for a complete session that ended more than 15 minutes ago", () => {
    const now = Date.parse("2026-07-07T12:21:00Z");
    const endedAt = "2026-07-07T12:05:00Z";
    expect(canResumeFromReport("complete", endedAt, now)).toBe(false);
  });

  it("returns false when endedAt is null", () => {
    const now = Date.parse("2026-07-07T12:10:00Z");
    expect(canResumeFromReport("complete", null, now)).toBe(false);
  });

  it("returns false for a non-complete status", () => {
    const now = Date.parse("2026-07-07T12:10:00Z");
    const endedAt = "2026-07-07T12:05:00Z";
    expect(canResumeFromReport("recording", endedAt, now)).toBe(false);
    expect(canResumeFromReport("planned", endedAt, now)).toBe(false);
  });

  it("is true at exactly the 15-minute boundary", () => {
    const endedAt = "2026-07-07T12:05:00Z";
    const now = Date.parse(endedAt) + FIFTEEN_MIN_MS;
    expect(canResumeFromReport("complete", endedAt, now)).toBe(true);
  });

  it("is false just past the 15-minute boundary", () => {
    const endedAt = "2026-07-07T12:05:00Z";
    const now = Date.parse(endedAt) + FIFTEEN_MIN_MS + 1;
    expect(canResumeFromReport("complete", endedAt, now)).toBe(false);
  });
});

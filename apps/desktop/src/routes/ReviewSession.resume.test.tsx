import { describe, it, expect } from "vitest";
import { canResumeFromReport, isAuditStale } from "./ReviewSession";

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

  it("returns false for a practice session even inside the window", () => {
    // Resume re-enters the live-call path, which cannot respawn the AI
    // counterpart — a practice roleplay must restart from the Practice
    // screen instead.
    const now = Date.parse("2026-07-07T12:10:00Z");
    const endedAt = "2026-07-07T12:05:00Z";
    expect(canResumeFromReport("complete", endedAt, now, true)).toBe(false);
  });

  it("treats an absent isPractice flag as a real call (resumable)", () => {
    const now = Date.parse("2026-07-07T12:10:00Z");
    const endedAt = "2026-07-07T12:05:00Z";
    expect(canResumeFromReport("complete", endedAt, now, undefined)).toBe(true);
  });
});

describe("isAuditStale", () => {
  it("is stale when the audit was created before this stop (resumed session's prior audit)", () => {
    // A resumed call: the latest audit on disk is from the PREVIOUS stop,
    // generated before the current stop's endedAt while the real one is
    // still generating.
    const auditCreatedAt = "2026-07-08T18:10:57Z";
    const endedAt = "2026-07-08T18:11:14Z";
    expect(isAuditStale(auditCreatedAt, endedAt)).toBe(true);
  });

  it("is not stale for a fresh call's audit created after endedAt", () => {
    // The current stop's audit is persisted ~20s after finish_session.
    const auditCreatedAt = "2026-07-08T18:11:37Z";
    const endedAt = "2026-07-08T18:11:14Z";
    expect(isAuditStale(auditCreatedAt, endedAt)).toBe(false);
  });

  it("is not stale when endedAt is null (still recording / never ended)", () => {
    expect(isAuditStale("2026-07-08T18:11:37Z", null)).toBe(false);
  });

  it("is not stale on unparseable timestamps (fail open to showing the audit)", () => {
    expect(isAuditStale("not-a-date", "2026-07-08T18:11:14Z")).toBe(false);
    expect(isAuditStale("2026-07-08T18:11:37Z", "not-a-date")).toBe(false);
  });
});

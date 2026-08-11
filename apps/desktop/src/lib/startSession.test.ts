import { describe, it, expect, vi, beforeEach } from "vitest";
import { startCallFromPicker } from "./startSession";
import { startLiveSession, startRecordingFromPlan } from "@/lib/ipc";
import { DISCOVERY_MODE, SALES_MODE } from "@/lib/types";

vi.mock("@/lib/ipc", () => ({
  startLiveSession: vi.fn().mockResolvedValue("fresh-sid"),
  startRecordingFromPlan: vi.fn().mockResolvedValue("plan-sid"),
}));

const mockStartLive = vi.mocked(startLiveSession);
const mockStartFromPlan = vi.mocked(startRecordingFromPlan);

describe("startCallFromPicker", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("mints a fresh session when no plan was picked", async () => {
    const sid = await startCallFromPicker(
      { mode: SALES_MODE, context: { notes: "they churn" } },
      { title: "Acme sync · Aug 7", calendarEventId: "ev-1" },
    );

    expect(sid).toBe("fresh-sid");
    expect(mockStartFromPlan).not.toHaveBeenCalled();
    expect(mockStartLive).toHaveBeenCalledWith({
      title: "Acme sync · Aug 7",
      mode: SALES_MODE,
      callContext: "they churn",
      attendeeEmails: undefined,
      calendarEventId: "ev-1",
    });
  });

  // The whole point of the change: a plan picked from a non-plan surface
  // reuses the PLANNED row, so the agenda/notes/attachments already attached
  // to it are what the coach runs against.
  it("reuses the planned session when a plan was picked", async () => {
    const sid = await startCallFromPicker(
      { mode: DISCOVERY_MODE, planId: "plan-7" },
      { attendeeEmails: ["riley@acme.com"], calendarEventId: "ev-2" },
    );

    expect(sid).toBe("plan-sid");
    expect(mockStartLive).not.toHaveBeenCalled();
    expect(mockStartFromPlan).toHaveBeenCalledWith("plan-7", {
      callContext: undefined,
      attendeeEmails: ["riley@acme.com"],
      calendarEventId: "ev-2",
    });
  });

  // The surface's context has to ride along, or a plan started from a
  // calendar event silently loses that event's saved notes.
  it("forwards the surface's context onto a picked plan", async () => {
    await startCallFromPicker(
      { mode: DISCOVERY_MODE, planId: "plan-7", context: { notes: "just raised" } },
      { attendeeEmails: ["riley@acme.com"], calendarEventId: "ev-2" },
    );

    expect(mockStartFromPlan).toHaveBeenCalledWith("plan-7", {
      callContext: "just raised",
      attendeeEmails: ["riley@acme.com"],
      calendarEventId: "ev-2",
    });
  });

  // A plan carries its own title; passing the meeting-composed one would
  // rename the founder's plan out from under them.
  it("does not forward the surface title to a picked plan", async () => {
    await startCallFromPicker({ mode: DISCOVERY_MODE, planId: "plan-7" }, { title: "Zoom · Aug 7" });

    const [, options] = mockStartFromPlan.mock.calls[0]!;
    expect(options).not.toHaveProperty("title");
  });

  // The picker no longer collects a manual domain override; keying is left
  // entirely to derivation (prep row, then attendee emails) on the Rust side.
  it("passes no company domain, leaving keying to derivation", async () => {
    const sid = await startCallFromPicker(
      { mode: DISCOVERY_MODE, context: { notes: "ask about churn" } },
      { title: "Acme intro", attendeeEmails: ["sam@acme.com"] },
    );

    expect(sid).toBe("fresh-sid");
    expect(mockStartLive).toHaveBeenCalledWith({
      title: "Acme intro",
      mode: DISCOVERY_MODE,
      callContext: "ask about churn",
      companyDomain: undefined,
      attendeeEmails: ["sam@acme.com"],
      calendarEventId: undefined,
    });
  });
});

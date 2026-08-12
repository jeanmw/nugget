import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { UpcomingCallsList } from "./UpcomingCalls";
import { getCompanyCallHistory, getEventPreps, type UpcomingEvent } from "@/lib/ipc";

const EVENT: UpcomingEvent = {
  id: "ev-1",
  title: "Acme intro",
  start_ts: Date.now() + 3_600_000,
  end_ts: Date.now() + 7_200_000,
  attendee_emails: ["sam@acme.com"],
  join_url: null,
};

const mockHistoryWithCalls = {
  domain: "acme.com",
  calls: [
    {
      sessionId: "s-1",
      startedAt: "2026-07-12T10:00:00Z",
      title: "Acme intro",
      headline: "They gated the pilot on SOC2",
      nextSteps: [],
    },
  ],
};

vi.mock("@/lib/ipc", () => ({
  getEventPreps: vi.fn(() => Promise.resolve([])),
  saveEventPrep: () => Promise.resolve(),
  getCompanyCallHistory: vi.fn(() => Promise.resolve(mockHistoryWithCalls)),
  recordUpcomingCallStarted: () => Promise.resolve(),
  // Pulled by ModePickerModal when the start picker opens.
  listCustomModes: () => Promise.resolve([]),
  listPlannedSessions: () => Promise.resolve([]),
}));

const mockGetEventPreps = vi.mocked(getEventPreps);
const mockGetCompanyCallHistory = vi.mocked(getCompanyCallHistory);

// UpcomingCallsList reads the active-session bar's refresh hook (to update
// it after starting a call from the picker), which throws outside its
// provider. Neither test here starts a call, so a stub is enough.
vi.mock("@/context/ActiveSessionContext", () => ({
  useActiveSession: () => ({ active: null, refresh: vi.fn() }),
}));

function renderEditorOpen(): void {
  render(
    <MemoryRouter>
      <UpcomingCallsList events={[EVENT]} variant="full" />
    </MemoryRouter>,
  );
  // The title itself has no click handler; the editor opens off the
  // context button, which reads "Add call context" until a prep row exists.
  fireEvent.click(screen.getByText("Add call context"));
}

describe("UpcomingCalls start picker", () => {
  afterEach(() => {
    cleanup();
  });

  it("does not echo saved call context back into the mode picker", async () => {
    // The saved prep still reaches the session — Rust resolves it from
    // `calendar_event_id` — but showing it on the start screen read as a
    // duplicate of something the founder had already written.
    const saved = "Talking to the CEO of Clearly about testing Nugget.";
    mockGetEventPreps.mockResolvedValueOnce([
      {
        eventId: EVENT.id,
        notes: saved,
        companyDomain: null,
        counterpartDisabled: false,
        updatedAt: "2026-08-11T00:00:00Z",
      },
    ]);

    render(
      <MemoryRouter>
        <UpcomingCallsList events={[EVENT]} variant="full" />
      </MemoryRouter>,
    );
    // Wait for the prep to land, so a passing assertion can't just mean
    // "the notes hadn't loaded yet".
    await screen.findByText("Call context");

    fireEvent.click(screen.getByText("Start now"));

    expect(await screen.findByText("Start a session")).toBeTruthy();
    expect(screen.queryByText(saved)).toBeNull();
    expect(screen.queryByDisplayValue(saved)).toBeNull();
    // The affordance for adding NEW context stays, collapsed.
    expect(screen.getByText("Add context for this call")).toBeTruthy();
  });
});

describe("UpcomingCalls editor", () => {
  // RTL's auto-cleanup registers via a global `afterEach`, which this repo's
  // vitest config doesn't enable (no `globals: true`), so without this each
  // `render()` in this file piles onto the previous one's DOM.
  afterEach(() => {
    cleanup();
  });

  it("shows the derived association with a remove control and no text input", async () => {
    renderEditorOpen();
    expect(await screen.findByText(/Previously with acme\.com/)).toBeTruthy();
    expect(screen.getByText("remove")).toBeTruthy();
    expect(screen.queryByPlaceholderText("acme.com")).toBeNull();
    expect(screen.queryByText(/Link to past calls/)).toBeNull();
  });

  it("offers undo after removing, restoring the association", async () => {
    renderEditorOpen();
    fireEvent.click(await screen.findByText("remove"));
    expect(screen.getByText(/Not linked to past calls/)).toBeTruthy();
    fireEvent.click(screen.getByText("undo"));
    expect(await screen.findByText(/Previously with acme\.com/)).toBeTruthy();
  });

  it("keeps the domain chip and its trailing text in one flex item, so the row gap doesn't float a comma ahead of it", async () => {
    mockGetCompanyCallHistory.mockResolvedValueOnce({ domain: "acme.com", calls: [] });
    renderEditorOpen();
    const chip = await screen.findByText("acme.com");
    const row = chip.closest(".gap-2");
    expect(row).toBeTruthy();
    // "Linked to" + [chip, ", no earlier calls yet"] + "remove": 3 direct
    // flex children, not 4. A separate sibling span for the trailing text
    // would put the row's gap-2 spacing between the chip and its comma.
    expect(row?.children.length).toBe(3);
    expect(row?.textContent).toBe("Linked toacme.com, no earlier calls yetremove");
  });

  it("seeds the removed state on reopen from a persisted counterpart_disabled prep row, not the linked state", async () => {
    mockGetEventPreps.mockResolvedValueOnce([
      {
        eventId: EVENT.id,
        notes: "Bring the pricing deck",
        companyDomain: null,
        counterpartDisabled: true,
        updatedAt: "2026-08-01T00:00:00Z",
      },
    ]);
    render(
      <MemoryRouter>
        <UpcomingCallsList events={[EVENT]} variant="full" />
      </MemoryRouter>,
    );
    // The prep row has notes, so the context button already reads "Call
    // context" rather than "Add call context" before the editor is opened.
    fireEvent.click(await screen.findByText("Call context"));
    expect(await screen.findByText(/Not linked to past calls/)).toBeTruthy();
    expect(screen.queryByText(/Previously with acme\.com/)).toBeNull();
  });
});

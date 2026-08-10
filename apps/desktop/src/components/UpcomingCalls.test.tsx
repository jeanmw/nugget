import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { UpcomingCallsList } from "./UpcomingCalls";
import type { UpcomingEvent } from "@/lib/ipc";

const EVENT: UpcomingEvent = {
  id: "ev-1",
  title: "Acme intro",
  start_ts: Date.now() + 3_600_000,
  end_ts: Date.now() + 7_200_000,
  attendee_emails: ["sam@acme.com"],
  join_url: null,
};

vi.mock("@/lib/ipc", () => ({
  getEventPreps: () => Promise.resolve([]),
  saveEventPrep: () => Promise.resolve(),
  getCompanyCallHistory: () =>
    Promise.resolve({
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
    }),
  recordUpcomingCallStarted: () => Promise.resolve(),
}));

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
});

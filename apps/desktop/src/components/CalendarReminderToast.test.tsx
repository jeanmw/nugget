import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { listen } from "@tauri-apps/api/event";
import CalendarReminderToast from "./CalendarReminderToast";
import { startCallFromPicker } from "@/lib/startSession";

interface MeetingSoonPayload {
  event_id: string;
  title: string;
  start_ts: number;
  join_url: string | null;
  lead_seconds: number;
  attendee_emails: string[];
}

const MEETING_SOON: MeetingSoonPayload = {
  event_id: "ev-1",
  title: "Acme intro",
  start_ts: Date.now() + 3_600_000,
  join_url: null,
  lead_seconds: 300,
  attendee_emails: ["sam@acme.com"],
};

type ListenHandler = (event: { payload: MeetingSoonPayload }) => void;

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@/lib/startSession", () => ({
  startCallFromPicker: vi.fn().mockResolvedValue("sid-9"),
}));

vi.mock("@/context/ActiveSessionContext", () => ({
  useActiveSession: () => ({ active: null, refresh: vi.fn() }),
}));

// The real picker walks through mode/plan selection UI unrelated to what
// this test checks (whether the reminder's attendee emails reach
// startCallFromPicker), so it's stubbed down to one button that fires a
// fixed selection.
vi.mock("@/components/ModePickerModal", () => ({
  default: ({
    open,
    onSelect,
  }: {
    open: boolean;
    onSelect: (selection: { mode: { kind: string; id: string } }) => void;
  }) =>
    open ? (
      <button onClick={() => onSelect({ mode: { kind: "builtin", id: "discovery" } })}>
        pick-mode
      </button>
    ) : null,
}));

const mockListen = vi.mocked(listen);
const mockStartCallFromPicker = vi.mocked(startCallFromPicker);

describe("CalendarReminderToast", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("forwards the reminder's attendee emails so a call started from it can key a counterpart", async () => {
    let meetingSoonHandler: ListenHandler | null = null;
    mockListen.mockImplementation((eventName, handler) => {
      if (eventName === "calendar:meeting_soon") {
        meetingSoonHandler = handler as ListenHandler;
      }
      return Promise.resolve(() => {});
    });

    render(
      <MemoryRouter>
        <CalendarReminderToast />
      </MemoryRouter>,
    );

    // Flush the mount-time listen() calls before firing the captured handler.
    await act(async () => {
      await Promise.resolve();
    });
    expect(meetingSoonHandler).not.toBeNull();

    act(() => {
      meetingSoonHandler?.({ payload: MEETING_SOON });
    });

    fireEvent.click(await screen.findByText("Start session"));
    fireEvent.click(await screen.findByText("pick-mode"));

    expect(mockStartCallFromPicker).toHaveBeenCalledTimes(1);
    const call = mockStartCallFromPicker.mock.calls[0];
    expect(call?.[1]).toMatchObject({
      calendarEventId: "ev-1",
      attendeeEmails: ["sam@acme.com"],
    });
  });
});

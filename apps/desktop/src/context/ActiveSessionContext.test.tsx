import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, act, cleanup } from "@testing-library/react";
import { ActiveSessionProvider, useActiveSession } from "./ActiveSessionContext";
import { getActiveSession } from "../lib/ipc";

const LIVE = {
  session_id: "sid-9",
  mode: "discovery",
  started_at: "2026-07-07T00:00:00Z",
  paused: false,
};

vi.mock("../lib/ipc", () => ({
  getActiveSession: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

const mockGetActiveSession = vi.mocked(getActiveSession);

function Probe(): JSX.Element {
  const { active, refresh } = useActiveSession();
  return (
    <div>
      <span>{active?.session_id ?? "none"}</span>
      <button onClick={() => void refresh()}>refresh</button>
    </div>
  );
}

describe("ActiveSessionProvider", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
    vi.useRealTimers();
  });

  it("hydrates active session on mount", async () => {
    mockGetActiveSession.mockResolvedValue(LIVE);
    render(
      <ActiveSessionProvider>
        <Probe />
      </ActiveSessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("sid-9")).toBeInTheDocument());
  });

  /* A failed lookup means "we don't know", never "no call is running".
   * Clearing here removes the SessionBar — and with it the only way to
   * stop a recording that is still running in Rust, which is the worst
   * failure mode a stealth recorder has. */
  it("keeps the last known session when a refresh fails", async () => {
    mockGetActiveSession.mockResolvedValue(LIVE);
    render(
      <ActiveSessionProvider>
        <Probe />
      </ActiveSessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("sid-9")).toBeInTheDocument());

    mockGetActiveSession.mockRejectedValue(new Error("ipc blew up"));
    await act(async () => {
      screen.getByText("refresh").click();
    });

    expect(screen.getByText("sid-9")).toBeInTheDocument();
  });

  /* A successful null IS authoritative — the call really did end. */
  it("clears when the backend authoritatively reports no session", async () => {
    mockGetActiveSession.mockResolvedValue(LIVE);
    render(
      <ActiveSessionProvider>
        <Probe />
      </ActiveSessionProvider>,
    );
    await waitFor(() => expect(screen.getByText("sid-9")).toBeInTheDocument());

    mockGetActiveSession.mockResolvedValue(null);
    await act(async () => {
      screen.getByText("refresh").click();
    });

    await waitFor(() => expect(screen.getByText("none")).toBeInTheDocument());
  });

  /* Without a retry a single transient failure strands the UI forever:
   * there is no polling and no "session started" event to recover from. */
  it("retries after a failed refresh and recovers", async () => {
    vi.useFakeTimers();
    mockGetActiveSession.mockRejectedValue(new Error("ipc blew up"));
    render(
      <ActiveSessionProvider>
        <Probe />
      </ActiveSessionProvider>,
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByText("none")).toBeInTheDocument();

    mockGetActiveSession.mockResolvedValue(LIVE);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(6000);
    });

    expect(screen.getByText("sid-9")).toBeInTheDocument();
  });
});

import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import SessionBar from "./SessionBar";
import { useActiveSession } from "@/context/ActiveSessionContext";
import { getSettings, stopLiveSession, closeCoachingOverlay } from "@/lib/ipc";

vi.mock("@/context/ActiveSessionContext", () => ({
  useActiveSession: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
  getSettings: vi.fn(),
  stopLiveSession: vi.fn().mockResolvedValue(undefined),
  closeCoachingOverlay: vi.fn().mockResolvedValue(undefined),
  getCustomMode: vi.fn().mockResolvedValue(null),
}));

const navigateMock = vi.fn();
vi.mock("react-router-dom", () => ({
  useNavigate: () => navigateMock,
}));

const mockUseActiveSession = vi.mocked(useActiveSession);
const mockGetSettings = vi.mocked(getSettings);
const mockStopLiveSession = vi.mocked(stopLiveSession);
const mockCloseCoachingOverlay = vi.mocked(closeCoachingOverlay);

const ACTIVE = {
  session_id: "sid-1",
  mode: "discovery",
  started_at: "2026-07-07T00:00:00Z",
  paused: false,
};

describe("SessionBar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    navigateMock.mockClear();
  });

  // RTL's auto-cleanup registers via a global `afterEach`, which this repo's
  // vitest config doesn't enable (no `globals: true`) — without this, each
  // `render()` in this file piles onto the previous one's DOM, and multiple
  // tests calling findByRole("button", { name: /^stop$/i }) then collide.
  afterEach(() => {
    cleanup();
  });

  it("renders when live and full mode", async () => {
    mockUseActiveSession.mockReturnValue({ active: ACTIVE, refresh: vi.fn() });
    mockGetSettings.mockResolvedValue({ ui: { coaching_window_mode: "full" } });

    render(<SessionBar />);

    expect(await screen.findByText(/recording/i)).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /back to call/i }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^stop$/i })).toBeInTheDocument();
  });

  it("renders nothing without an active session", () => {
    mockUseActiveSession.mockReturnValue({ active: null, refresh: vi.fn() });
    mockGetSettings.mockResolvedValue({ ui: { coaching_window_mode: "full" } });

    const { container } = render(<SessionBar />);

    expect(container).toBeEmptyDOMElement();
  });

  it("hidden in compact mode", async () => {
    mockUseActiveSession.mockReturnValue({ active: ACTIVE, refresh: vi.fn() });
    mockGetSettings.mockResolvedValue({ ui: { coaching_window_mode: "compact" } });

    const { container } = render(<SessionBar />);

    await vi.waitFor(() => {
      expect(container).toBeEmptyDOMElement();
    });
  });

  // Regression: stopping from this app-wide bar (e.g. full mode with a
  // manually-opened overlay, after navigating away from LiveSession) used
  // to only call stopLiveSession + navigate, leaving the pill/overlay
  // stuck open. It must tear the overlay down too, mirroring LiveSession's
  // handleStop.
  it("closes the coaching overlay on stop", async () => {
    const refreshMock = vi.fn();
    mockUseActiveSession.mockReturnValue({ active: ACTIVE, refresh: refreshMock });
    mockGetSettings.mockResolvedValue({ ui: { coaching_window_mode: "full" } });

    render(<SessionBar />);

    const stopButton = await screen.findByRole("button", { name: /^stop$/i });
    fireEvent.click(stopButton);

    await vi.waitFor(() => {
      expect(mockStopLiveSession).toHaveBeenCalledWith("sid-1", "user_stop");
      expect(mockCloseCoachingOverlay).toHaveBeenCalled();
      expect(navigateMock).toHaveBeenCalledWith("/session/sid-1");
    });
  });

  it("still closes the overlay and navigates when stopLiveSession fails", async () => {
    mockUseActiveSession.mockReturnValue({ active: ACTIVE, refresh: vi.fn() });
    mockGetSettings.mockResolvedValue({ ui: { coaching_window_mode: "full" } });
    mockStopLiveSession.mockRejectedValueOnce(new Error("boom"));

    render(<SessionBar />);

    const stopButton = await screen.findByRole("button", { name: /^stop$/i });
    fireEvent.click(stopButton);

    await vi.waitFor(() => {
      expect(mockCloseCoachingOverlay).toHaveBeenCalled();
      expect(navigateMock).toHaveBeenCalledWith("/session/sid-1");
    });
  });
});

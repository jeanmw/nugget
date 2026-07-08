import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen } from "@testing-library/react";
import SessionBar from "./SessionBar";
import { useActiveSession } from "@/context/ActiveSessionContext";
import { getSettings } from "@/lib/ipc";

vi.mock("@/context/ActiveSessionContext", () => ({
  useActiveSession: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
  getSettings: vi.fn(),
  stopLiveSession: vi.fn().mockResolvedValue(undefined),
  getCustomMode: vi.fn().mockResolvedValue(null),
}));

const navigateMock = vi.fn();
vi.mock("react-router-dom", () => ({
  useNavigate: () => navigateMock,
}));

const mockUseActiveSession = vi.mocked(useActiveSession);
const mockGetSettings = vi.mocked(getSettings);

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
});

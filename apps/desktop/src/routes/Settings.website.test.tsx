import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Settings from "./Settings";

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: () => Promise.resolve("0.0.0-test"),
}));
vi.mock("@tauri-apps/api/event", () => ({
  emit: () => Promise.resolve(),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: () => Promise.resolve(),
}));

const fetchFounderWebsiteContext = vi.fn((_url: string) =>
  Promise.resolve("Nugget records calls and coaches founders live."),
);

// Settings.tsx pulls in GoogleCalendarSection and PermissionsSection, which
// each hit @/lib/ipc on their own, so the mock has to cover the whole page's
// surface, not just the fields this file exercises.
vi.mock("@/lib/ipc", () => ({
  getSettings: () =>
    Promise.resolve({
      founder: {
        website: "nugget.rocks",
      },
      privacy: { install_id: "install-1" },
    }),
  updateSettings: () => Promise.resolve(),
  setLaunchAtLogin: () => Promise.resolve(),
  getGoogleCalendarStatus: () =>
    Promise.resolve({ enabled: false, connected: false, email: null }),
  disconnectGoogleCalendar: () => Promise.resolve(),
  googleCalendarStart: () => Promise.resolve(""),
  getPermissionStatus: () =>
    Promise.resolve({
      mic: "granted",
      screen_recording: "granted",
      notifications: "granted",
    }),
  openMicrophoneSettings: () => Promise.resolve(),
  openNotificationSettings: () => Promise.resolve(),
  openScreenRecordingSettings: () => Promise.resolve(),
  fetchFounderWebsiteContext: (url: string) => fetchFounderWebsiteContext(url),
}));

function renderSettings(): void {
  render(
    <MemoryRouter>
      <Settings />
    </MemoryRouter>,
  );
}

describe("Settings website context", () => {
  // RTL's auto-cleanup registers via a global `afterEach`, which this
  // repo's vitest config doesn't enable (no `globals: true`).
  afterEach(() => {
    cleanup();
    fetchFounderWebsiteContext.mockClear();
  });

  it("fetches into an editable box and keeps edits", async () => {
    renderSettings();
    fireEvent.click(await screen.findByText("Fetch"));
    const box = await screen.findByLabelText(/From your site/i);
    expect((box as HTMLTextAreaElement).value).toContain("Nugget records calls");
    fireEvent.change(box, { target: { value: "My own words" } });
    expect((box as HTMLTextAreaElement).value).toBe("My own words");
  });

  it("no longer claims the page is never fetched", async () => {
    renderSettings();
    expect(await screen.findByText(/Your company or product website/)).toBeTruthy();
    expect(screen.queryByText(/never fetched/i)).toBeNull();
  });

  it("warns when the website changed after the text was fetched", async () => {
    renderSettings();
    fireEvent.click(await screen.findByText("Fetch"));
    await screen.findByLabelText(/From your site/i);
    // Same site in a different written form must NOT warn.
    fireEvent.change(screen.getByPlaceholderText("e.g. nugget.rocks"), {
      target: { value: "https://www.nugget.rocks/" },
    });
    expect(screen.queryByText(/no longer matches/i)).toBeNull();
    // A genuinely different site must.
    fireEvent.change(screen.getByPlaceholderText("e.g. nugget.rocks"), {
      target: { value: "newthing.com" },
    });
    expect(await screen.findByText(/no longer matches/i)).toBeTruthy();
  });
});

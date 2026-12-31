import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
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
const recordFounderWebsiteContextToggled = vi.fn((_enabled: boolean) =>
  Promise.resolve(),
);
const updateSettings = vi.fn(() => Promise.resolve());

// Settings.tsx pulls in GoogleCalendarSection and PermissionsSection, which
// each hit @/lib/ipc on their own, so the mock has to cover the whole page's
// surface, not just the fields this file exercises.
vi.mock("@/lib/ipc", () => ({
  getSettings: () =>
    Promise.resolve({
      founder: {
        website: "nugget.rocks",
        include_website_context: true,
      },
      privacy: { install_id: "install-1" },
    }),
  updateSettings: () => updateSettings(),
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
  recordFounderWebsiteContextToggled: (enabled: boolean) =>
    recordFounderWebsiteContextToggled(enabled),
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
    recordFounderWebsiteContextToggled.mockClear();
    updateSettings.mockClear();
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
    fireEvent.change(screen.getByPlaceholderText("e.g. yourcompany.com"), {
      target: { value: "https://www.nugget.rocks/" },
    });
    expect(screen.queryByText(/no longer matches/i)).toBeNull();
    // A genuinely different site must.
    fireEvent.change(screen.getByPlaceholderText("e.g. yourcompany.com"), {
      target: { value: "newthing.com" },
    });
    expect(await screen.findByText(/no longer matches/i)).toBeTruthy();
  });

  it("emits telemetry only when the include-in-calls toggle actually changes on save", async () => {
    renderSettings();
    fireEvent.click(await screen.findByLabelText(/Include this in my calls/i));
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => {
      expect(recordFounderWebsiteContextToggled).toHaveBeenCalledTimes(1);
    });
    expect(recordFounderWebsiteContextToggled).toHaveBeenCalledWith(false);

    // Saving again with the toggle unchanged must not report a second flip.
    // Waits on updateSettings (rather than a fixed delay) so this doesn't
    // race the save's own microtask; a before/after count, since the other
    // founder fields autosave on their own debounce and may also call it.
    const callsBeforeSecondSave = updateSettings.mock.calls.length;
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => {
      expect(updateSettings.mock.calls.length).toBeGreaterThan(callsBeforeSecondSave);
    });
    expect(recordFounderWebsiteContextToggled).toHaveBeenCalledTimes(1);
  });
});
